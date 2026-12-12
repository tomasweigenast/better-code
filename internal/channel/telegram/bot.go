// Package telegram is a Channel that mirrors sessions to a Telegram bot and
// injects messages back into them. Only allowlisted user IDs are served.
package telegram

import (
	"context"
	"encoding/json"
	"fmt"
	"log/slog"
	"os"
	"os/exec"
	"path/filepath"
	"sort"
	"strconv"
	"strings"
	"sync"
	"time"

	"github.com/tomasweigenast/better-code/internal/ask"
	"github.com/tomasweigenast/better-code/internal/channel"
	"github.com/tomasweigenast/better-code/internal/delegation"
	"github.com/tomasweigenast/better-code/internal/events"
	"github.com/tomasweigenast/better-code/internal/ipc"
	"github.com/tomasweigenast/better-code/internal/live"
	"github.com/tomasweigenast/better-code/internal/plan"
	"github.com/tomasweigenast/better-code/internal/session"
	"github.com/tomasweigenast/better-code/internal/workflow"
)

type Config struct {
	Token string  `json:"token"`
	Users []int64 `json:"users"` // allowed Telegram user IDs; private chat id == user id
}

// LoadConfig reads BC_TELEGRAM_TOKEN / BC_TELEGRAM_USERS (comma separated),
// falling back to ~/.better-code/telegram.json. ok=false means not configured.
func LoadConfig() (cfg Config, ok bool, err error) {
	cfg.Token = os.Getenv("BC_TELEGRAM_TOKEN")
	for _, f := range strings.Split(os.Getenv("BC_TELEGRAM_USERS"), ",") {
		if f = strings.TrimSpace(f); f != "" {
			id, e := strconv.ParseInt(f, 10, 64)
			if e != nil {
				return cfg, false, fmt.Errorf("BC_TELEGRAM_USERS: %q is not a user id", f)
			}
			cfg.Users = append(cfg.Users, id)
		}
	}
	if cfg.Token == "" {
		b, e := os.ReadFile(filepath.Join(ipc.Home(), "telegram.json"))
		if e != nil {
			return cfg, false, nil
		}
		if e := json.Unmarshal(b, &cfg); e != nil {
			return cfg, false, fmt.Errorf("telegram.json: %w", e)
		}
	}
	if cfg.Token == "" {
		return cfg, false, nil
	}
	if len(cfg.Users) == 0 {
		return cfg, false, fmt.Errorf("telegram token set but no allowed users (BC_TELEGRAM_USERS)")
	}
	return cfg, true, nil
}

type Bot struct {
	cfg Config
	api *api
	log *slog.Logger

	mu     sync.Mutex
	active map[int64]string // chat -> session id
}

func New(cfg Config, log *slog.Logger) *Bot {
	return &Bot{
		cfg: cfg, log: log, active: map[int64]string{},
		api: &api{base: "https://api.telegram.org/bot" + cfg.Token, http: defaultHTTP},
	}
}

func (b *Bot) Name() string { return "telegram" }

func (b *Bot) allowed(id int64) bool {
	for _, u := range b.cfg.Users {
		if u == id {
			return true
		}
	}
	return false
}

func (b *Bot) Run(ctx context.Context, ctl channel.Control) error {
	go b.mirror(ctx, ctl)
	offset := 0
	for ctx.Err() == nil {
		us, err := b.api.updates(ctx, offset)
		if err != nil {
			if ctx.Err() == nil {
				b.log.Warn("telegram poll", "err", err)
				select {
				case <-ctx.Done():
				case <-time.After(3 * time.Second):
				}
			}
			continue
		}
		for _, u := range us {
			offset = u.ID + 1
			b.handle(ctx, ctl, u)
		}
	}
	return nil
}

// mirror forwards hook events to every allowed user.
func (b *Bot) mirror(ctx context.Context, ctl channel.Control) {
	ch, cancel := ctl.Subscribe()
	defer cancel()
	for {
		select {
		case <-ctx.Done():
			return
		case e, ok := <-ch:
			if !ok {
				return
			}
			text, btns := render(e, managed(ctl, e.SessionID))
			if text == "" {
				continue
			}
			if n := sessionName(ctl, e.SessionID); n != "" {
				text = strings.Replace(text, "["+e.SessionID+"]", "["+n+"]", 1)
			}
			real := isSession(ctl, e.SessionID)
			for _, u := range b.cfg.Users {
				if real {
					b.setActiveIfNone(u, e.SessionID)
				}
				if err := b.api.sendText(ctx, u, text, btns); err != nil {
					b.log.Warn("telegram send", "err", err)
				}
			}
		}
	}
}

// sessionName is the name of session id ("" if unnamed or unknown).
func sessionName(ctl channel.Control, id string) string {
	if id == "" {
		return ""
	}
	for _, s := range ctl.Sessions() {
		if s.ID == id {
			return s.Name
		}
	}
	return ""
}

// resolveSession finds a session by id, else by the name of a running one.
func resolveSession(ctl channel.Control, ref string) (session.Info, bool) {
	var byName session.Info
	found := false
	for _, s := range ctl.Sessions() {
		if s.ID == ref {
			return s, true
		}
		if ref != "" && s.Name == ref && (!found || s.Running) {
			byName, found = s, true
		}
	}
	return byName, found
}

// label is "name (id)" for a named session, else its id.
func label(s session.Info) string {
	if s.Name == "" {
		return s.ID
	}
	return s.Name + " (" + s.ID + ")"
}

// isSession reports whether id is a PTY session (not a headless stage's
// pseudo-id), so it can become a chat's active session.
func isSession(ctl channel.Control, id string) bool {
	if id == "" {
		return false
	}
	for _, s := range ctl.Sessions() {
		if s.ID == id {
			return true
		}
	}
	return false
}

// managed reports whether a workflow or plan drives session id: its turns
// are followed up by the engine, so Continue/clear buttons would interfere.
func managed(ctl channel.Control, id string) bool {
	if id == "" {
		return false
	}
	if wf, ok := ctl.(channel.Workflow); ok {
		if _, ok := wf.WorkflowStates()[id]; ok {
			return true
		}
	}
	if pl, ok := ctl.(channel.Plans); ok {
		for _, s := range pl.PlanStates() {
			for _, st := range s.Stages {
				if st.Session == id {
					return true
				}
			}
		}
	}
	return false
}

// cb builds a callback button, dropping it when the data exceeds Telegram's
// 64-byte limit (long plan/stage ids): the command still works by hand.
func cb(text string, parts ...string) []button {
	d := strings.Join(parts, ":")
	if len(d) > 64 {
		return nil
	}
	return []button{{text, d}}
}

func row(bs ...[]button) [][]button {
	var r []button
	for _, b := range bs {
		r = append(r, b...)
	}
	if len(r) == 0 {
		return nil
	}
	return [][]button{r}
}

// questionButtons offers one button per option plus a free-text reply.
func questionButtons(q ask.Question) [][]button {
	var rows [][]button
	for i, o := range q.Options {
		label := fmt.Sprintf("%d. %s", i+1, o)
		if r := []rune(label); len(r) > 40 {
			label = string(r[:39]) + "…"
		}
		if b := cb(label, "q", q.ID, strconv.Itoa(i+1)); b != nil {
			rows = append(rows, b)
		}
	}
	return append(rows, row(cb("✍️ Responder", "r", q.ID))...)
}

// replyMarker tags the force-reply prompt; a reply to it answers question id.
const replyMarker = "↩️ Respuesta a "

// render turns a hook event into a message, or "" to skip it. managed
// sessions (workflow/plan) get no Continue/clear/Esc buttons on Stop.
func render(e events.Event, managed bool) (string, [][]button) {
	tag := ""
	if e.SessionID != "" {
		tag = "[" + e.SessionID + "] "
	}
	switch e.Name {
	case "Stop":
		msg := e.Field("last_assistant_message")
		if msg == "" {
			if p := e.Field("transcript_path"); p != "" {
				msg = lastText(p)
			}
		}
		msg, _ = workflow.Confirmed(msg)
		head := tag + "✅ turno terminado"
		if d := diffLine(e); d != "" {
			head += " · " + d
		}
		if managed {
			return head + "\n\n" + msg, nil
		}
		return head + "\n\n" + msg, [][]button{{
			{"Continuar", "k:" + e.SessionID + ":continue"},
			{"/clear", "k:" + e.SessionID + ":clear"},
			{"Esc", "k:" + e.SessionID + ":esc"},
		}}
	case "Notification":
		switch {
		case flag(e, "bc_duplicate"):
			return "", nil // the PermissionRequest message already asked
		case flag(e, "bc_api_error"):
			return tag + "⚠️ error de API: " + e.Field("message"), nil
		case flag(e, "bc_waiting"):
			text := tag + "⏳ Esperando tu respuesta"
			if p := e.Field("transcript_path"); p != "" {
				if last := lastText(p); last != "" {
					text += "\n\n" + delegation.Truncate(last, 1500)
				}
			}
			return text, nil
		}
		return tag + "🔔 " + e.Field("message"), [][]button{{
			{"Sí (Enter)", "k:" + e.SessionID + ":enter"},
			{"No (Esc)", "k:" + e.SessionID + ":esc"},
		}}
	case "PermissionRequest":
		var p struct {
			Tool        string          `json:"tool_name"`
			Input       json.RawMessage `json:"tool_input"`
			Suggestions json.RawMessage `json:"permission_suggestions"`
		}
		_ = json.Unmarshal(e.Payload, &p)
		text := tag + "🔐 Claude pide permiso: " + p.Tool
		if s := live.Summary(p.Tool, p.Input); s != "" {
			text += " `" + s + "`"
		}
		btns := []button{{"Sí (Enter)", "k:" + e.SessionID + ":enter"}}
		if s := strings.TrimSpace(string(p.Suggestions)); s != "" && s != "null" && s != "[]" {
			btns = append(btns, button{"Sí, no preguntar más", "k:" + e.SessionID + ":always"})
		}
		btns = append(btns, button{"No (Esc)", "k:" + e.SessionID + ":esc"})
		return text, [][]button{btns}
	case "PreCompact":
		return tag + "🗜 compactando contexto", nil
	case live.AlertEvent:
		var a live.Alert
		if json.Unmarshal(e.Payload, &a) != nil {
			return "", nil
		}
		switch a.Kind {
		case "context":
			return tag + "🧠 " + a.Text + ": considerá /compact o /clear", nil
		case "stuck":
			return tag + "🐢 sesión trabada: " + a.Text, [][]button{{
				{"Esc", "k:" + e.SessionID + ":esc"},
				{"Continuar", "k:" + e.SessionID + ":continue"},
			}}
		case "plan_summary":
			return "🏁 " + a.Text, nil
		case "agent_stalled":
			// The checks' parent may be a session or a headless stage.
			return tag + a.Text, row(cb("➡️ claude", "a", a.Delegation, "sw", "claude"), cb("⏹ Detener", "a", a.Delegation, "stop"))
		}
		return tag + a.Text, nil
	case workflow.EventName:
		var n workflow.Notice
		if json.Unmarshal(e.Payload, &n) != nil || n.Text == "" {
			return "", nil
		}
		if n.Ask {
			return tag + n.Text, [][]button{{
				{"Aprobar", "k:" + e.SessionID + ":approve"},
				{"Rechazar", "k:" + e.SessionID + ":reject"},
			}}
		}
		return tag + n.Text, nil
	case plan.EventName:
		var n plan.Notice
		// Questions arrive (with buttons) as bc.ask events.
		if json.Unmarshal(e.Payload, &n) != nil || n.Text == "" || n.Echo || strings.HasPrefix(n.Text, "❓") {
			return "", nil
		}
		label := "[plan " + n.Plan
		if n.Stage != "" {
			label += "/" + n.Stage
		}
		var btns [][]button
		switch n.Status {
		case plan.Failed, plan.Blocked, plan.Interrupted:
			if n.Stage != "" {
				btns = row(cb("🔁 Reintentar", "p", n.Plan, n.Stage, "retry"), cb("✖️ Cancelar plan", "p", n.Plan, "", "cancel"))
			}
		}
		return label + "] " + n.Text, btns
	case delegation.EventName:
		var n delegation.Notice
		if json.Unmarshal(e.Payload, &n) != nil {
			return "", nil
		}
		who := "🤖 " + n.Role
		if n.Backend != "" {
			who += " (" + n.Backend + ")"
		}
		switch n.Action {
		case "start":
			return tag + who + " delegado: " + delegation.Truncate(firstLine(n.Brief), 200), nil
		case "end":
			if !n.OK {
				return tag + "⚠️ " + who + " falló: " + n.Error, nil
			}
			return tag + "✔️ " + who + " terminó\n\n" + delegation.Truncate(n.Answer, 1500), nil
		}
		return "", nil
	case askEvent:
		var n struct {
			Action   string       `json:"action"`
			Question ask.Question `json:"question"`
		}
		if json.Unmarshal(e.Payload, &n) != nil || n.Action != "asked" {
			return "", nil
		}
		q := n.Question
		if q.Plan != "" {
			tag = "[plan " + q.Plan + "/" + q.Stage + "] "
		}
		return tag + q.Summary("/answer "+q.ID), questionButtons(q)
	case "SessionStart":
		return tag + "▶️ sesión iniciada", nil
	case "SessionEnd":
		return tag + "⏹ sesión terminada", nil
	}
	return "", nil
}

// flag reports whether a boolean field bc added to the payload is true.
func flag(e events.Event, key string) bool {
	var m map[string]any
	if json.Unmarshal(e.Payload, &m) != nil {
		return false
	}
	v, _ := m[key].(bool)
	return v
}

// diffLine summarizes the diff bc attached to a Stop event ("3 archivos +10 −2").
func diffLine(e events.Event) string {
	var p struct {
		Diff *live.Diff `json:"bc_diff"`
	}
	if json.Unmarshal(e.Payload, &p) != nil || p.Diff == nil || p.Diff.Files == 0 {
		return ""
	}
	return fmt.Sprintf("%d archivos +%d −%d", p.Diff.Files, p.Diff.Added, p.Diff.Removed)
}

func (b *Bot) setActiveIfNone(chat int64, id string) {
	b.mu.Lock()
	defer b.mu.Unlock()
	if b.active[chat] == "" {
		b.active[chat] = id
	}
}

func (b *Bot) session(chat int64, ctl channel.Control) string {
	b.mu.Lock()
	id := b.active[chat]
	b.mu.Unlock()
	if id != "" {
		return id
	}
	var last string
	for _, s := range ctl.Sessions() {
		if s.Running {
			last = s.ID
		}
	}
	return last
}

func (b *Bot) handle(ctx context.Context, ctl channel.Control, u update) {
	switch {
	case u.Message != nil && u.Message.From != nil:
		if !b.allowed(u.Message.From.ID) {
			b.log.Warn("telegram: rejected user", "id", u.Message.From.ID)
			return
		}
		chat := u.Message.Chat.ID
		text := strings.TrimSpace(u.Message.Text)
		if r := u.Message.ReplyTo; r != nil && strings.HasPrefix(r.Text, replyMarker) && !strings.HasPrefix(text, "/") {
			id, _, _ := strings.Cut(strings.TrimPrefix(r.Text, replyMarker), ":")
			text = "/answer " + strings.TrimSpace(id) + " " + text
		}
		reply := b.command(ctx, ctl, chat, text)
		if reply != "" {
			_ = b.api.sendText(ctx, chat, reply, nil)
		}
	case u.Callback != nil:
		if !b.allowed(u.Callback.From.ID) {
			return
		}
		c := u.Callback
		if id, ok := strings.CutPrefix(c.Data, "r:"); ok && c.Message != nil {
			// Free-text answer: prompt a reply that handle() maps back.
			b.api.answer(ctx, c.ID, "")
			_ = b.api.forceReply(ctx, c.Message.Chat.ID, replyMarker+id+": escribí tu respuesta")
			return
		}
		res, final := b.callback(ctl, c.Data)
		b.api.answer(ctx, c.ID, res)
		if final && c.Message != nil {
			b.api.done(ctx, c.Message.Chat.ID, c.Message.ID, c.Message.Text, "→ "+res)
		}
	}
}

// callback runs a button; final means the message's buttons are spent
// (approved, answered, retried...) and get replaced by the outcome.
func (b *Bot) callback(ctl channel.Control, data string) (string, bool) {
	p := strings.Split(data, ":")
	switch {
	case len(p) == 3 && p[0] == "q":
		qs, ok := ctl.(channel.Questions)
		if !ok {
			return "preguntas no disponibles", false
		}
		if err := qs.AnswerQuestion(p[1], p[2]); err != nil {
			return err.Error(), false
		}
		return "respondido: " + p[2], true
	case len(p) == 4 && p[0] == "p":
		pl, ok := ctl.(channel.Plans)
		if !ok {
			return "planes no disponibles", false
		}
		msg, err := pl.PlanAction(p[1], p[3], p[2], "")
		if err != nil {
			return err.Error(), false
		}
		if msg == "" {
			msg = p[3] + " ok"
		}
		return firstLine(msg), true
	case len(p) >= 3 && p[0] == "a":
		return agentAction(ctl, p[1], p[2:])
	case len(p) != 3 || p[0] != "k":
		return "?", false
	}
	id, act := p[1], p[2]
	var err error
	switch act {
	case "continue":
		err = ctl.Send(id, "continuá", true)
	case "clear":
		err = ctl.Send(id, "/clear", true)
	case "esc":
		err = ctl.Raw(id, []byte{0x1b})
	case "enter":
		err = ctl.Raw(id, []byte{'\r'})
	case "always":
		// The permission dialog's 2nd option: yes, and don't ask again.
		err = ctl.Raw(id, []byte{'2'})
	case "approve", "reject":
		wf, ok := ctl.(channel.Workflow)
		if !ok {
			return "workflow no disponible", false
		}
		if act == "approve" {
			err = wf.Approve(id)
		} else {
			err = wf.Reject(id, "")
		}
		if err == nil {
			return map[string]string{"approve": "aprobado", "reject": "rechazado"}[act], true
		}
	default:
		return "?", false
	}
	if err != nil {
		return err.Error(), false
	}
	return "ok", false
}

func (b *Bot) reply(ctx context.Context, chat int64, text string, btns [][]button) {
	if err := b.api.sendText(ctx, chat, text, btns); err != nil {
		b.log.Warn("telegram send", "err", err)
	}
}

// agentAction stops a headless agent (args: stop) or hands its work to
// another one (args: sw <backend> [model]).
func agentAction(ctl channel.Control, id string, args []string) (string, bool) {
	ag, ok := ctl.(channel.Agents)
	if !ok {
		return "agentes no disponibles", false
	}
	switch {
	case args[0] == "stop":
		if err := ag.StopDelegation(id); err != nil {
			return err.Error(), false
		}
		return "detenido", true
	case (args[0] == "sw" || args[0] == "switch") && len(args) >= 2:
		to := workflow.AgentSpec{Backend: args[1]}
		if len(args) > 2 {
			to.Model = args[2]
		}
		if err := ag.SwitchDelegation(id, to); err != nil {
			return err.Error(), false
		}
		return "sigue con " + strings.Join(args[1:], "/"), true
	}
	return "uso: /agent <id> stop | switch <backend> [modelo]", false
}

// planAction runs `/plan <id> <action> [stage] [text]`.
func planAction(pl channel.Plans, f []string) string {
	id, act := f[0], f[1]
	stage, text := "", ""
	switch act {
	case "start", "clean":
	case "cancel":
		if len(f) > 2 {
			stage = f[2]
		}
	case "switch":
		if len(f) < 4 {
			return "uso: /plan " + id + " switch <etapa> backend=<b> model=<m> effort=<e> executor=session|headless"
		}
		stage = f[2]
		var ed plan.StageEdit
		for _, kv := range f[3:] {
			k, v, _ := strings.Cut(kv, "=")
			switch k {
			case "backend":
				ed.Backend = &v
			case "model":
				ed.Model = &v
			case "effort":
				ed.Effort = &v
			case "executor":
				ed.Executor = &v
			default:
				return "opción desconocida " + strconv.Quote(k) + " (backend, model, effort, executor)"
			}
		}
		b, _ := json.Marshal(ed)
		text = string(b)
	case "retry", "approve", "reject":
		if len(f) < 3 {
			return "uso: /plan " + id + " " + act + " <etapa>"
		}
		stage, text = f[2], strings.Join(f[3:], " ")
	default:
		return "acción desconocida " + strconv.Quote(act) + " (start, cancel, clean, retry, approve, reject, switch)"
	}
	msg, err := pl.PlanAction(id, act, stage, text)
	if err != nil {
		return "⚠️ " + err.Error()
	}
	if msg == "" {
		msg = act + " ok"
	}
	return msg
}

// planButtons offers what makes sense for a plan's current state.
func planButtons(pl channel.Plans, id string) [][]button {
	for _, s := range pl.PlanStates() {
		if s.ID != id {
			continue
		}
		var rows [][]button
		live := false
		for _, st := range s.Plan.Stages {
			ss := s.Stages[st.ID]
			if ss == nil {
				continue
			}
			switch ss.Status {
			case plan.Running:
				live = true
				rows = append(rows, row(cb("⏹ Cancelar "+st.ID, "p", id, st.ID, "cancel"))...)
			case plan.Pending:
				live = true
			case plan.Failed, plan.Blocked, plan.Interrupted:
				rows = append(rows, row(cb("🔁 Reintentar "+st.ID, "p", id, st.ID, "retry"))...)
			}
		}
		switch {
		case !s.Started:
			rows = append(rows, row(cb("▶️ Start", "p", id, "", "start"))...)
		case live:
			rows = append(rows, row(cb("✖️ Cancelar", "p", id, "", "cancel"))...)
		default:
			rows = append(rows, row(cb("🧹 Clean", "p", id, "", "clean"))...)
		}
		return rows
	}
	return nil
}

type item struct {
	text string
	btns [][]button
}

// pending lists what waits on the user: workflow/stage approvals and open
// questions, each with its buttons.
func pending(ctl channel.Control) []item {
	var items []item
	if wf, ok := ctl.(channel.Workflow); ok {
		where := map[string]string{} // session -> plan/stage
		if pl, ok := ctl.(channel.Plans); ok {
			for _, s := range pl.PlanStates() {
				for sid, st := range s.Stages {
					if st.Session != "" {
						where[st.Session] = "plan " + s.ID + "/" + sid
					}
				}
			}
		}
		states := wf.WorkflowStates()
		ids := make([]string, 0, len(states))
		for id := range states {
			ids = append(ids, id)
		}
		sort.Strings(ids)
		for _, id := range ids {
			if states[id] != workflow.AwaitingApproval {
				continue
			}
			label := id
			if w := where[id]; w != "" {
				label = w
			}
			items = append(items, item{"⏸ [" + label + "] espera aprobación",
				row(cb("Aprobar", "k", id, "approve"), cb("Rechazar", "k", id, "reject"))})
		}
	}
	if qs, ok := ctl.(channel.Questions); ok {
		for _, q := range qs.QuestionList() {
			tag := ""
			switch {
			case q.Plan != "":
				tag = "[plan " + q.Plan + "/" + q.Stage + "] "
			case q.Session != "":
				tag = "[" + q.Session + "] "
			}
			items = append(items, item{tag + q.Summary("/answer "+q.ID), questionButtons(q)})
		}
	}
	return items
}

func firstLine(s string) string {
	s = strings.TrimSpace(s)
	if i := strings.IndexByte(s, '\n'); i >= 0 {
		return s[:i]
	}
	return s
}

const help = `/sessions — listar sesiones
/attach <id|nombre> — elegir sesión activa
/rename [nombre] — nombrar la sesión activa (sin nombre: lo borra)
/send <texto> — enviar a la sesión activa
/slash <cmd> — enviar /<cmd> (ej: /slash clear)
/run — arrancar el workflow (primer prompt de la cola)
/queue [add <prompt>] — ver o agregar prompts a la cola
/approve — aprobar el resultado pendiente
/reject <feedback> — rechazar y mandar feedback a Claude
/wf — estado del workflow
/plan [id] — planes multi-etapa (sin id: lista; con id: estado y botones)
/plan <id> start|cancel|clean — manejar un plan
/plan <id> retry|approve <etapa> — reintentar/aprobar una etapa
/plan <id> reject <etapa> <feedback> — rechazar una etapa
/plan <id> cancel <etapa> — cancelar solo esa etapa
/plan <id> switch <etapa> backend=<b> model=<m> — cambiar el agente de una etapa (sigue con su trabajo)
/agent <id> stop | switch <backend> [modelo] — detener o cambiar un agente headless (checks)
/pending — todo lo que espera tu respuesta (aprobaciones y preguntas)
/answer <id> <texto> — responder la pregunta de un agente (bc ask); también /answer <plan> <etapa> <texto>
/status — estado de la sesión activa
/diff — git diff --stat en su directorio
/stop — Esc (interrumpir)
/kill <id|nombre> — matar sesión
Texto libre se envía a la sesión activa.`

func (b *Bot) command(ctx context.Context, ctl channel.Control, chat int64, text string) string {
	if text == "" {
		return ""
	}
	if !strings.HasPrefix(text, "/") {
		return b.send(ctl, chat, text)
	}
	cmd, arg, _ := strings.Cut(text, " ")
	cmd = strings.TrimPrefix(cmd, "/")
	if i := strings.IndexByte(cmd, '@'); i >= 0 { // /cmd@botname
		cmd = cmd[:i]
	}
	arg = strings.TrimSpace(arg)
	switch cmd {
	case "start", "help":
		return help
	case "sessions", "ls":
		var sb strings.Builder
		cur := b.session(chat, ctl)
		for _, s := range ctl.Sessions() {
			st := "running"
			if !s.Running {
				st = fmt.Sprintf("exited(%d)", s.Exit)
			}
			mark := " "
			if s.ID == cur {
				mark = "*"
			}
			fmt.Fprintf(&sb, "%s %s  %s  %s\n", mark, label(s), st, s.Dir)
		}
		if sb.Len() == 0 {
			return "no hay sesiones (bc run en una terminal)"
		}
		return sb.String()
	case "attach":
		if s, ok := resolveSession(ctl, arg); ok {
			b.mu.Lock()
			b.active[chat] = s.ID
			b.mu.Unlock()
			return "sesión activa: " + label(s)
		}
		return "no existe la sesión " + strconv.Quote(arg)
	case "rename":
		rn, ok := ctl.(channel.Renamer)
		if !ok {
			return "renombrar no disponible"
		}
		id := b.session(chat, ctl)
		if id == "" {
			return "sin sesión activa"
		}
		if err := rn.Rename(id, arg); err != nil {
			return "⚠️ " + err.Error()
		}
		if arg == "" {
			return "sesión " + id + " sin nombre"
		}
		return "sesión " + id + " ahora se llama " + arg
	case "plan":
		pl, ok := ctl.(channel.Plans)
		if !ok {
			return "planes no disponibles"
		}
		if arg == "" {
			return pl.PlanList()
		}
		f := strings.Fields(arg)
		if len(f) == 1 {
			st, err := pl.PlanStatus(arg)
			if err != nil {
				return "⚠️ " + err.Error()
			}
			b.reply(ctx, chat, st, planButtons(pl, arg))
			return ""
		}
		return planAction(pl, f)
	case "agent":
		f := strings.Fields(arg)
		if len(f) < 2 {
			return "uso: /agent <id> stop | switch <backend> [modelo]"
		}
		res, _ := agentAction(ctl, f[0], f[1:])
		return res
	case "pending", "inbox":
		items := pending(ctl)
		if len(items) == 0 {
			return "nada pendiente"
		}
		// One message per item so each keeps its own buttons.
		for _, it := range items {
			b.reply(ctx, chat, it.text, it.btns)
		}
		return ""
	case "answer":
		f := strings.SplitN(arg, " ", 3)
		if len(f) >= 2 && isQuestionID(f[0]) {
			qs, ok := ctl.(channel.Questions)
			if !ok {
				return "preguntas no disponibles"
			}
			if err := qs.AnswerQuestion(f[0], strings.TrimSpace(strings.TrimPrefix(arg, f[0]))); err != nil {
				return "⚠️ " + err.Error()
			}
			return "respuesta enviada"
		}
		pl, ok := ctl.(channel.Plans)
		if !ok {
			return "planes no disponibles"
		}
		if len(f) < 3 || strings.TrimSpace(f[2]) == "" {
			return "uso: /answer <id> <texto>  o  /answer <plan> <etapa> <texto>"
		}
		if err := pl.PlanAnswer(f[0], f[1], strings.TrimSpace(f[2])); err != nil {
			return "⚠️ " + err.Error()
		}
		return "respuesta enviada"
	case "run", "approve", "reject", "queue", "wf":
		return b.workflow(ctl, chat, cmd, arg)
	case "send":
		return b.send(ctl, chat, arg)
	case "slash":
		return b.send(ctl, chat, "/"+strings.TrimPrefix(arg, "/"))
	case "stop":
		id := b.session(chat, ctl)
		if id == "" {
			return "sin sesión activa"
		}
		if err := ctl.Raw(id, []byte{0x1b}); err != nil {
			return err.Error()
		}
		return "Esc enviado"
	case "kill":
		if s, ok := resolveSession(ctl, arg); ok {
			arg = s.ID
		}
		if err := ctl.Kill(arg); err != nil {
			return err.Error()
		}
		return "killed " + arg
	case "status":
		id := b.session(chat, ctl)
		for _, s := range ctl.Sessions() {
			if s.ID == id {
				st := "running"
				if !s.Running {
					st = fmt.Sprintf("exited(%d)", s.Exit)
				}
				return fmt.Sprintf("%s  %s  %s  hace %s", label(s), st, s.Dir, time.Since(s.Started).Round(time.Second))
			}
		}
		return "sin sesión activa"
	case "diff":
		id := b.session(chat, ctl)
		for _, s := range ctl.Sessions() {
			if s.ID == id {
				out, err := exec.CommandContext(ctx, "git", "-C", s.Dir, "diff", "--stat").CombinedOutput()
				if err != nil {
					return "git diff: " + err.Error() + "\n" + string(out)
				}
				if len(out) == 0 {
					return "sin cambios"
				}
				return string(out)
			}
		}
		return "sin sesión activa"
	}
	// Unknown /command: treat as a Claude slash command (e.g. /compact).
	return b.send(ctl, chat, text)
}

func (b *Bot) workflow(ctl channel.Control, chat int64, cmd, arg string) string {
	wf, ok := ctl.(channel.Workflow)
	if !ok {
		return "workflow no disponible"
	}
	id := b.session(chat, ctl)
	if id == "" {
		return "sin sesión activa (bc run en una terminal)"
	}
	var err error
	switch cmd {
	case "run":
		var msg string
		if msg, err = wf.WorkflowStart(id); err == nil {
			return msg
		}
	case "approve":
		if err = wf.Approve(id); err == nil {
			return "aprobado"
		}
	case "reject":
		if err = wf.Reject(id, arg); err == nil {
			return "rechazado, feedback enviado"
		}
	case "wf":
		return wf.WorkflowStatus(id)
	case "queue":
		if sub, rest, _ := strings.Cut(arg, " "); sub == "add" {
			var name string
			if name, err = wf.QueueAdd(id, rest); err == nil {
				return "en cola: " + name
			}
			break
		}
		var names []string
		if names, err = wf.QueueList(id); err == nil {
			if len(names) == 0 {
				return "cola vacía"
			}
			return strings.Join(names, "\n")
		}
	}
	return err.Error()
}

func (b *Bot) send(ctl channel.Control, chat int64, text string) string {
	if text == "" {
		return "uso: /send <texto>"
	}
	id := b.session(chat, ctl)
	if id == "" {
		return "sin sesión activa (bc run en una terminal)"
	}
	if err := ctl.Send(id, text, true); err != nil {
		return err.Error()
	}
	return ""
}

// askEvent is daemon.AskEvent (not imported: the daemon imports channels).
const askEvent = "bc.ask"

// isQuestionID reports whether s looks like a bc ask question id (q12).
func isQuestionID(s string) bool {
	if len(s) < 2 || s[0] != 'q' {
		return false
	}
	for _, r := range s[1:] {
		if r < '0' || r > '9' {
			return false
		}
	}
	return true
}

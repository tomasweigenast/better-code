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
	"strconv"
	"strings"
	"sync"
	"time"

	"github.com/tomasweigenast/better-code/internal/channel"
	"github.com/tomasweigenast/better-code/internal/events"
	"github.com/tomasweigenast/better-code/internal/ipc"
	"github.com/tomasweigenast/better-code/internal/plan"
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
			text, btns := render(e)
			if text == "" {
				continue
			}
			for _, u := range b.cfg.Users {
				b.setActiveIfNone(u, e.SessionID)
				if err := b.api.sendText(ctx, u, text, btns); err != nil {
					b.log.Warn("telegram send", "err", err)
				}
			}
		}
	}
}

// render turns a hook event into a message, or "" to skip it.
func render(e events.Event) (string, [][]button) {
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
		return tag + "✅ turno terminado\n\n" + msg, [][]button{{
			{"Continuar", "k:" + e.SessionID + ":continue"},
			{"/clear", "k:" + e.SessionID + ":clear"},
			{"Esc", "k:" + e.SessionID + ":esc"},
		}}
	case "Notification":
		return tag + "🔔 " + e.Field("message"), [][]button{{
			{"Sí (Enter)", "k:" + e.SessionID + ":enter"},
			{"No (Esc)", "k:" + e.SessionID + ":esc"},
		}}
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
		if json.Unmarshal(e.Payload, &n) != nil || n.Text == "" || n.Echo {
			return "", nil
		}
		label := "[plan " + n.Plan
		if n.Stage != "" {
			label += "/" + n.Stage
		}
		return label + "] " + n.Text, nil
	case askEvent:
		var n struct {
			Action   string `json:"action"`
			Question struct {
				ID, Plan, Text string
			} `json:"question"`
		}
		// Plan questions already arrive as plan notices.
		if json.Unmarshal(e.Payload, &n) != nil || n.Action != "asked" || n.Question.Plan != "" {
			return "", nil
		}
		return tag + "❓ " + n.Question.Text + "\n\nRespondé con: /answer " + n.Question.ID + " <respuesta>", nil
	case "SessionStart":
		return tag + "▶️ sesión iniciada", nil
	case "SessionEnd":
		return tag + "⏹ sesión terminada", nil
	}
	return "", nil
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
		reply := b.command(ctx, ctl, chat, strings.TrimSpace(u.Message.Text))
		if reply != "" {
			_ = b.api.sendText(ctx, chat, reply, nil)
		}
	case u.Callback != nil:
		if !b.allowed(u.Callback.From.ID) {
			return
		}
		b.api.answer(ctx, u.Callback.ID, b.callback(ctl, u.Callback.Data))
	}
}

func (b *Bot) callback(ctl channel.Control, data string) string {
	p := strings.Split(data, ":")
	if len(p) != 3 || p[0] != "k" {
		return "?"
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
	case "approve", "reject":
		wf, ok := ctl.(channel.Workflow)
		if !ok {
			return "workflow no disponible"
		}
		if act == "approve" {
			err = wf.Approve(id)
		} else {
			err = wf.Reject(id, "")
		}
	default:
		return "?"
	}
	if err != nil {
		return err.Error()
	}
	return "ok"
}

const help = `/sessions — listar sesiones
/attach <id> — elegir sesión activa
/send <texto> — enviar a la sesión activa
/slash <cmd> — enviar /<cmd> (ej: /slash clear)
/run — arrancar el workflow (primer prompt de la cola)
/queue [add <prompt>] — ver o agregar prompts a la cola
/approve — aprobar el resultado pendiente
/reject <feedback> — rechazar y mandar feedback a Claude
/wf — estado del workflow
/plan [id] — planes multi-etapa (sin id: lista)
/answer <id> <texto> — responder la pregunta de un agente (bc ask); también /answer <plan> <etapa> <texto>
/status — estado de la sesión activa
/diff — git diff --stat en su directorio
/stop — Esc (interrumpir)
/kill <id> — matar sesión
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
			fmt.Fprintf(&sb, "%s %s  %s  %s\n", mark, s.ID, st, s.Dir)
		}
		if sb.Len() == 0 {
			return "no hay sesiones (bc run en una terminal)"
		}
		return sb.String()
	case "attach":
		for _, s := range ctl.Sessions() {
			if s.ID == arg {
				b.mu.Lock()
				b.active[chat] = arg
				b.mu.Unlock()
				return "sesión activa: " + arg
			}
		}
		return "no existe la sesión " + strconv.Quote(arg)
	case "plan":
		pl, ok := ctl.(channel.Plans)
		if !ok {
			return "planes no disponibles"
		}
		if arg == "" {
			return pl.PlanList()
		}
		st, err := pl.PlanStatus(arg)
		if err != nil {
			return "⚠️ " + err.Error()
		}
		return st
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
				return fmt.Sprintf("%s  %s  %s  hace %s", s.ID, st, s.Dir, time.Since(s.Started).Round(time.Second))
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

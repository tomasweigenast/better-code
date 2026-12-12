package daemon

import (
	"bufio"
	"context"
	"encoding/json"
	"fmt"
	"net"
	"strings"
	"text/tabwriter"
	"time"

	"github.com/tomasweigenast/better-code/internal/ask"
	"github.com/tomasweigenast/better-code/internal/events"
	"github.com/tomasweigenast/better-code/internal/ipc"
	"github.com/tomasweigenast/better-code/internal/tlog"
	"github.com/tomasweigenast/better-code/internal/workflow"
)

// AskEvent is published (and logged) when a question is asked, answered or
// cancelled. Payload: AskNotice.
const AskEvent = "bc.ask"

// AskNotice is the payload of AskEvent.
type AskNotice struct {
	Action   string       `json:"action"` // asked, answered, cancelled
	Question ask.Question `json:"question"`
}

func (d *Daemon) publishAsk(q ask.Question) {
	action := "asked"
	switch {
	case q.Cancelled:
		action = "cancelled"
	case !q.Answered.IsZero():
		action = "answered"
	}
	b, _ := json.Marshal(AskNotice{Action: action, Question: q})
	d.Publish(events.Event{Time: time.Now(), SessionID: q.Session, Name: AskEvent, Payload: b})
}

func (d *Daemon) approveACP(del workflow.Delegation, role string) func(context.Context, string) bool {
	if d.Questions == nil {
		return nil
	}
	return func(ctx context.Context, action string) bool {
		if ctx.Err() != nil {
			return false
		}
		q := ask.Question{
			Session: del.Session, Dir: del.Dir, Role: role,
			Text: "¿Permitir esta operación de Command Code? " + tlog.Truncate(action, 2000),
			Kind: ask.KindSingle, Options: []string{"Permitir una vez", "Denegar"}, Recommended: 1,
		}
		if d.Plans != nil {
			if p, s, project, ok := d.Plans.StageAt(del.Dir, del.Session); ok {
				q.Plan, q.Stage, q.Project = p, s, project
			}
		}
		q = d.Questions.Ask(q)
		defer d.Questions.Cancel(func(pending ask.Question) bool { return pending.ID == q.ID })
		if _, err := d.Questions.Wait(ctx, q.ID); err != nil || ctx.Err() != nil {
			return false
		}
		q, ok := d.Questions.Get(q.ID)
		return ok && q.Reply != nil && len(q.Reply.Selected) == 1 && q.Reply.Selected[0] == 0
	}
}

// askOp serves `bc ask` / `bc answer` / `bc questions`. "wait" blocks until
// the question is answered or the client goes away (it then stays pending,
// and `bc ask --wait <id>` picks it up again).
func (d *Daemon) askOp(c net.Conn, br *bufio.Reader, req ipc.Request) ipc.Response {
	switch req.Action {
	case "ask":
		q := ask.Question{Session: req.ID, Dir: req.Dir, Role: req.Stage, Text: req.Text}
		if len(req.Payload) > 0 {
			var c struct {
				Kind        string   `json:"kind"`
				Options     []string `json:"options"`
				Recommended int      `json:"recommended"`
			}
			if err := json.Unmarshal(req.Payload, &c); err != nil {
				return ipc.Response{Error: err.Error()}
			}
			q.Kind, q.Options, q.Recommended = c.Kind, c.Options, c.Recommended
		}
		if err := q.Validate(); err != nil {
			return ipc.Response{Error: err.Error()}
		}
		if p, st, proj, ok := d.Plans.StageAt(req.Dir, req.ID); ok {
			q.Plan, q.Stage, q.Project = p, st, proj
		}
		if q.Session != "" {
			if _, err := d.get(q.Session); err != nil {
				q.Session = "" // a stale BC_SESSION_ID inherited from elsewhere
			}
		}
		q = d.Questions.Ask(q)
		return ipc.Response{OK: true, ID: q.ID}
	case "wait":
		ctx, cancel := context.WithCancel(context.Background())
		defer cancel()
		go func() { // the client hanging up (timeout, Ctrl-C) ends the wait
			_, _ = br.ReadByte()
			cancel()
		}()
		a, err := d.Questions.Wait(ctx, req.ID)
		if err != nil {
			return ipc.Response{Error: err.Error()}
		}
		return ipc.Response{OK: true, ID: req.ID, Message: a}
	case "cancel":
		d.Questions.Cancel(func(q ask.Question) bool { return q.ID == req.ID })
		return ipc.Response{OK: true}
	case "answer":
		var err error
		if len(req.Payload) > 0 {
			var r ask.Reply
			if err = json.Unmarshal(req.Payload, &r); err == nil {
				_, err = d.Questions.Reply(req.ID, r)
			}
		} else {
			_, err = d.Questions.Answer(req.ID, req.Text)
		}
		if err != nil {
			return ipc.Response{Error: err.Error()}
		}
		return ipc.Response{OK: true, Message: "respuesta enviada"}
	case "ls":
		return ipc.Response{OK: true, Message: questionTable(d.Questions.Pending())}
	}
	return ipc.Response{Error: fmt.Sprintf("unknown ask action %q", req.Action)}
}

func questionTable(qs []ask.Question) string {
	if len(qs) == 0 {
		return "no hay preguntas pendientes\n"
	}
	var sb strings.Builder
	w := tabwriter.NewWriter(&sb, 0, 4, 2, ' ', 0)
	fmt.Fprintln(w, "ID\tDE\tHACE\tPREGUNTA")
	for _, q := range qs {
		fmt.Fprintf(w, "%s\t%s\t%s\t%s\n", q.ID, askerLabel(q), time.Since(q.Asked).Round(time.Second), strings.ReplaceAll(q.Text, "\n", " "))
	}
	w.Flush()
	return sb.String()
}

func askerLabel(q ask.Question) string {
	switch {
	case q.Plan != "":
		return "plan " + q.Plan + "/" + q.Stage
	case q.Session != "":
		return "sesión " + q.Session
	}
	return q.Dir
}

// Questions lists pending questions (dashboard, Telegram).
func (d *Daemon) QuestionList() []ask.Question { return d.Questions.Pending() }

// ReplyQuestion answers a question with a structured reply (dashboard).
func (d *Daemon) ReplyQuestion(id string, r ask.Reply) error {
	_, err := d.Questions.Reply(id, r)
	return err
}

// AnswerQuestion answers a question by id (dashboard, Telegram).
func (d *Daemon) AnswerQuestion(id, text string) error {
	_, err := d.Questions.Answer(id, text)
	return err
}

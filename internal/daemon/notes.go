package daemon

import (
	"encoding/json"
	"fmt"
	"strings"
	"time"

	"github.com/tomasweigenast/better-code/internal/events"
	"github.com/tomasweigenast/better-code/internal/ipc"
	"github.com/tomasweigenast/better-code/internal/notes"
)

// NoteEvent is published when an agent adds a note. Payload: notes.Note.
const NoteEvent = "bc.note"

// noteScope finds the scope (plan or project dir) and the stage of a caller.
func (d *Daemon) noteScope(dir, session string) (scope, planID, stage string) {
	if p, st, _, ok := d.Plans.StageAt(dir, session); ok {
		return notes.ScopeFor(p, ""), p, st
	}
	if session != "" {
		if s, err := d.get(session); err == nil && s.Dir != "" {
			dir = s.Dir
		}
	}
	return notes.ScopeFor("", dir), "", ""
}

// noteOp serves `bc note` and `bc result`. Request: ID = session, Dir = cwd,
// Stage = BC_ROLE, Action add|ls|get; add carries the note as Payload.
func (d *Daemon) noteOp(req ipc.Request) ipc.Response {
	scope, planID, stage := d.noteScope(req.Dir, req.ID)
	switch req.Action {
	case "add":
		var n notes.Note
		if err := json.Unmarshal(req.Payload, &n); err != nil {
			return ipc.Response{Error: err.Error()}
		}
		n.Scope, n.Plan, n.Stage, n.Role, n.Session, n.Dir = scope, planID, stage, req.Stage, req.ID, req.Dir
		n, err := d.Notes.Add(n)
		if err != nil {
			return ipc.Response{Error: err.Error()}
		}
		b, _ := json.Marshal(n)
		d.Publish(events.Event{Time: n.Time, SessionID: req.ID, Name: NoteEvent, Payload: b})
		return ipc.Response{OK: true, ID: n.ID}
	case "ls":
		var f notes.Filter
		if len(req.Payload) > 0 {
			if err := json.Unmarshal(req.Payload, &f); err != nil {
				return ipc.Response{Error: err.Error()}
			}
		}
		var b strings.Builder
		for _, n := range d.Notes.List(scope, f) {
			b.WriteString(n.Line() + "\n")
		}
		return ipc.Response{OK: true, Message: strings.TrimRight(b.String(), "\n")}
	case "get":
		n, ok := d.Notes.Get(scope, req.Text)
		if !ok {
			return ipc.Response{Error: fmt.Sprintf("no note %q here", req.Text)}
		}
		msg := n.Line()
		if n.Body != "" {
			msg += "\n\n" + n.Body
		}
		return ipc.Response{OK: true, Message: msg}
	}
	return ipc.Response{Error: fmt.Sprintf("unknown note action %q", req.Action)}
}

// withNotes appends to a check agent's answer the findings and result it sent
// with bc note / bc result during its run, so the workflow machine reads them
// even when the answer itself is just a short summary.
func (d *Daemon) withNotes(out, dir, role string, since time.Time) string {
	if d.Notes == nil {
		return out
	}
	scope, _, _ := d.noteScope(dir, "")
	f := notes.Findings(d.Notes.List(scope, notes.Filter{Role: role, Dir: dir, Since: since}))
	if f == "" {
		return out
	}
	return strings.TrimRight(out, "\n") + "\n\n" + f
}

// ContextUsed is the % of the context window session id uses (workflow
// compaction).
func (d *Daemon) ContextUsed(id string) float64 {
	if s, ok := d.Live.Get(id); ok {
		return s.Context
	}
	return 0
}

package daemon

import (
	"encoding/json"
	"fmt"
	"strings"
	"time"

	"github.com/tomasweigenast/better-code/internal/events"
	"github.com/tomasweigenast/better-code/internal/ipc"
	"github.com/tomasweigenast/better-code/internal/notes"
	"github.com/tomasweigenast/better-code/internal/workflow"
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
		// The agent comes from BC_AGENT (delegated agents); a stage's own
		// agent is the stage's backend/model.
		if n.Agent == "" && n.Role == "" && planID != "" && stage != "" {
			n.Agent = d.Plans.StageAgent(planID, stage)
		}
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
		return ipc.Response{OK: true, Message: notes.Lines(d.Notes.List(scope, f))}
	case "get":
		n, ok := d.Notes.Get(scope, req.Text)
		if !ok {
			return ipc.Response{Error: fmt.Sprintf("no note %q here", req.Text)}
		}
		return ipc.Response{OK: true, Message: n.Full()}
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

// answerNotes saves a check's answer as notes when the check sent none
// during its run (its bc commands failed, e.g. in a sandbox that blocks bc's
// socket): one note per RISK/NIT/INFO line and a result note, so later
// stages and the gate see them. It reports whether it saved any.
func (d *Daemon) answerNotes(out, dir, role, author string, since time.Time) bool {
	if d.Notes == nil || strings.TrimSpace(out) == "" {
		return false
	}
	scope, planID, stage := d.noteScope(dir, "")
	if len(d.Notes.List(scope, notes.Filter{Role: role, Dir: dir, Since: since})) > 0 {
		return false
	}
	found := workflow.Findings(out)
	verdict := workflow.TestResult(out)
	if len(found) == 0 && verdict == "" && !strings.Contains(strings.ToUpper(out), "SIN HALLAZGOS") {
		return false
	}
	base := notes.Note{Scope: scope, Plan: planID, Stage: stage, Role: role, Agent: author, Dir: dir}
	count := map[string]int{}
	add := func(n notes.Note) bool {
		n, err := d.Notes.Add(n)
		if err != nil {
			d.log.Warn("save check finding as note", "role", role, "err", err)
			return false
		}
		b, _ := json.Marshal(n)
		d.Publish(events.Event{Time: n.Time, Name: NoteEvent, Payload: b})
		return true
	}
	saved := false
	for _, f := range found {
		if f.Text == "" {
			continue
		}
		n := base
		n.Kind = strings.ToLower(f.Kind)
		n.Title = f.Text
		if len(n.Title) > 300 {
			n.Title, n.Body = strings.ToValidUTF8(n.Title[:290], "")+"…", f.Text
		}
		if add(n) {
			saved = true
			count[n.Kind]++
		}
	}
	n := base
	n.Kind, n.Verdict = notes.KindResult, notes.VerdictOK
	if verdict == "FALLA" || (verdict == "" && count[notes.KindRisk] > 0) {
		n.Verdict = notes.VerdictFail
	}
	n.Title = fmt.Sprintf("%d risk, %d nit, %d info (de su respuesta: bc no respondió durante el check)",
		count[notes.KindRisk], count[notes.KindNit], count[notes.KindInfo])
	return add(n) || saved
}

// ContextUsed is the % of the context window session id uses (workflow
// compaction).
func (d *Daemon) ContextUsed(id string) float64 {
	if s, ok := d.Live.Get(id); ok {
		return s.Context
	}
	return 0
}

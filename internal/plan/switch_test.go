package plan

import (
	"context"
	"encoding/json"
	"os"
	"path/filepath"
	"strings"
	"sync"
	"testing"

	"github.com/tomasweigenast/better-code/internal/events"
	"github.com/tomasweigenast/better-code/internal/workflow"
)

// Cancelling one stage leaves the others running; switching the cancelled
// stage's agent retries it with the new agent and the previous work.
func TestEngineCancelAndSwitchStage(t *testing.T) {
	var mu sync.Mutex
	var briefs []workflow.Delegation
	del := func(ctx context.Context, d workflow.Delegation) (string, error) {
		mu.Lock()
		briefs = append(briefs, d)
		mu.Unlock()
		if d.Role == "implement" && strings.HasPrefix(d.Brief, "a\n") && d.Agent.Backend != "other" {
			_ = os.WriteFile(filepath.Join(d.Dir, "partial.txt"), []byte("x"), 0o644)
			<-ctx.Done()
			return "", ctx.Err()
		}
		return fakeDelegate(ctx, d)
	}
	e, _, _, repo := setup(t, del)
	s, err := e.Submit(repo, mustParse(t, `name: cs
finish: []
defaults: {executor: headless, checks: []}
stages:
- {id: A, prompt: a}
- {id: B, prompt: b}
`), "", true)
	if err != nil {
		t.Fatal(err)
	}
	status := func(id string) Status {
		e.mu.Lock()
		defer e.mu.Unlock()
		return s.Stages[id].Status
	}
	waitFor(t, "A implementing", func() bool {
		mu.Lock()
		defer mu.Unlock()
		return len(briefs) > 0 && status("A") == Running
	})
	if err := e.CancelStage(s.ID, "A"); err != nil {
		t.Fatal(err)
	}
	waitFor(t, "A cancelled, B done", func() bool { return status("A") == Cancelled && status("B") == Done })

	backend := "other"
	if err := e.SwitchStage(s.ID, "A", StageEdit{Backend: &backend}, nil); err != nil {
		t.Fatal(err)
	}
	waitFor(t, "A done with the new agent", func() bool { return status("A") == Done })
	mu.Lock()
	defer mu.Unlock()
	last := briefs[len(briefs)-1]
	for _, d := range briefs {
		if d.Role == "implement" && d.Agent.Backend == "other" {
			last = d
		}
	}
	if last.Agent.Backend != "other" || !strings.Contains(last.Brief, "partial.txt") || !strings.Contains(last.Brief, "Pedido original") {
		t.Fatalf("new agent did not get the previous work: %+v", last)
	}
	if last.Session == "" {
		t.Fatal("implement runs must be supervised (session set)")
	}
}

// Switching a running session stage restarts it with the new options, and the
// new attempt is told why and what is in the worktree.
func TestEngineSwitchRunningSessionStage(t *testing.T) {
	e, h, wf, repo := setup(t, nil)
	s, err := e.Submit(repo, mustParse(t, `name: ss
finish: []
defaults: {checks: []}
stages:
- {id: A, prompt: original task, model: sonnet}
`), "", true)
	if err != nil {
		t.Fatal(err)
	}
	current := func() StageState {
		e.mu.Lock()
		defer e.mu.Unlock()
		return *s.Stages["A"]
	}
	waitFor(t, "first session", func() bool { return current().Session == "s1" && wf.State("s1") != "" })
	h.Publish(events.Event{SessionID: "s1", Name: "SessionStart", Payload: json.RawMessage(`{"session_id":"c1"}`)})
	waitFor(t, "initial prompt", func() bool { return len(h.Sent("s1")) == 1 })
	if err := os.WriteFile(filepath.Join(current().Worktree, "draft.txt"), []byte("wip"), 0o644); err != nil {
		t.Fatal(err)
	}
	model := "opus"
	if err := e.SwitchStage(s.ID, "A", StageEdit{Model: &model}, nil); err != nil {
		t.Fatal(err)
	}
	waitFor(t, "second session", func() bool { return current().Session == "s2" && wf.State("s2") != "" })
	if st := current(); st.Status != Running || st.Attempts != 2 {
		t.Fatalf("%+v", st)
	}
	h.Publish(events.Event{SessionID: "s2", Name: "SessionStart"})
	waitFor(t, "continuation", func() bool { return len(h.Sent("s2")) == 1 })
	text := h.Sent("s2")[0]
	if !strings.Contains(text, "cambio de agente") || !strings.Contains(text, "draft.txt") || !strings.Contains(text, "original task") {
		t.Fatalf("missing handoff: %q", text)
	}
	log, _ := os.ReadFile(LogPath(s, "A"))
	if !strings.Contains(string(log), "claude --model opus") {
		t.Fatalf("new model not used: %s", log)
	}
	h.Publish(events.Event{SessionID: "s2", Name: "Stop", Payload: json.RawMessage(`{"last_assistant_message":"BC_READY"}`)})
	waitFor(t, "done", func() bool { return current().Status == Done })
}

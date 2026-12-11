package daemon

import (
	"context"
	"encoding/json"
	"io"
	"log/slog"
	"os"
	"path/filepath"
	"strings"
	"testing"
	"time"

	"github.com/tomasweigenast/better-code/internal/delegation"
	"github.com/tomasweigenast/better-code/internal/ipc"
	"github.com/tomasweigenast/better-code/internal/workflow"
)

func TestDelegateEvents(t *testing.T) {
	t.Setenv("BC_HOME", t.TempDir())
	d := New(slog.New(slog.NewTextHandler(io.Discard, nil)))
	ch, cancel := d.Subscribe()
	defer cancel()
	send := func(event string, v any) {
		b, _ := json.Marshal(v)
		if !d.onDelegate(ipc.Request{Op: ipc.OpDelegate, ID: "s1", Event: event, Payload: b}) {
			t.Fatalf("%s rejected", event)
		}
	}
	send(delegation.EventName, delegation.Notice{Action: "start", Info: delegation.Info{ID: "d1", Role: "explore", Backend: "x", Parent: "s1"}})
	send(delegation.OutputEvent, delegation.Chunk{ID: "d1", Data: "abc"})
	backlog, _, stop, err := d.AttachDelegation("d1")
	if err != nil || string(backlog) != "abc" {
		t.Fatalf("%q %v", backlog, err)
	}
	stop()
	send(delegation.EventName, delegation.Notice{Action: "end", Info: delegation.Info{ID: "d1", OK: true, Answer: "ok"}})
	l := d.DelegationList()
	if len(l) != 1 || l[0].Running || l[0].Answer != "ok" || l[0].Output != 3 {
		t.Fatalf("%+v", l)
	}
	names := []string{}
	for len(names) < 3 {
		select {
		case e := <-ch:
			names = append(names, e.Name)
		case <-time.After(2 * time.Second):
			t.Fatalf("events %v", names)
		}
	}
	if names[1] != delegation.OutputEvent {
		t.Fatalf("%v", names)
	}
	if d.onDelegate(ipc.Request{Event: "nope"}) {
		t.Fatal("unknown event accepted")
	}
}

// A session's workflow step shows up as a child delegation with its output.
func TestWorkflowStepIsChildDelegation(t *testing.T) {
	home := t.TempDir()
	t.Setenv("BC_HOME", home)
	d := New(slog.New(slog.NewTextHandler(io.Discard, nil)))
	yml := "backends:\n  fake:\n    command: sh\n    args: [-c, \"cat >/dev/null; echo reviewed\"]\n"
	if err := os.WriteFile(filepath.Join(d.Store.Home, "backends.yml"), []byte(yml), 0o600); err != nil {
		t.Fatal(err)
	}
	var log strings.Builder
	dir := t.TempDir()
	out, err := d.delegateAgent(context.Background(), workflow.Delegation{Role: "review", Brief: "look", Dir: dir,
		Agent: workflow.AgentSpec{Backend: "fake"}, Out: &log, Session: "s1"})
	if err != nil || !strings.Contains(out, "reviewed") {
		t.Fatalf("%q %v", out, err)
	}
	l := d.DelegationList()
	if len(l) != 1 || l[0].Parent != "s1" || l[0].Role != "review" || l[0].Running || !l[0].OK {
		t.Fatalf("%+v", l)
	}
	backlog, _, stop, err := d.AttachDelegation(l[0].ID)
	if err != nil {
		t.Fatal(err)
	}
	stop()
	if !strings.Contains(string(backlog), "reviewed") || !strings.Contains(log.String(), "reviewed") {
		t.Fatalf("backlog %q log %q", backlog, log.String())
	}
	// Headless stages (no session) are not registered.
	if _, err := d.delegateAgent(context.Background(), workflow.Delegation{Role: "review", Brief: "x", Dir: dir,
		Agent: workflow.AgentSpec{Backend: "fake"}}); err != nil {
		t.Fatal(err)
	}
	if n := len(d.DelegationList()); n != 1 {
		t.Fatalf("%d delegations", n)
	}
}

func TestStopWorkflowCheckLeavesSiblingRunning(t *testing.T) {
	t.Setenv("BC_HOME", t.TempDir())
	d := New(slog.New(slog.NewTextHandler(io.Discard, nil)))
	config := `backends:
  blocked:
    command: sh
    args: [-c, 'echo started; sleep 60 & wait']
`
	if err := os.WriteFile(filepath.Join(d.Store.Home, "backends.yml"), []byte(config), 0o600); err != nil {
		t.Fatal(err)
	}
	ctx, cancel := context.WithTimeout(context.Background(), 5*time.Second)
	defer cancel()
	ch, unsubscribe := d.Subscribe()
	defer unsubscribe()
	dir := t.TempDir()
	results := make(chan error, 2)
	for _, role := range []string{"review", "tests"} {
		go func() {
			_, err := d.delegateAgent(ctx, workflow.Delegation{Role: role, Dir: dir,
				Session: "parent", Agent: workflow.AgentSpec{Backend: "blocked"}})
			results <- err
		}()
	}
	started := 0
	for started < 2 {
		select {
		case e := <-ch:
			if e.Name == delegation.OutputEvent {
				started++
			}
		case <-ctx.Done():
			t.Fatal("checks did not start")
		}
	}
	for _, run := range d.DelegationList() {
		if run.Role == "review" {
			if !run.Stoppable {
				t.Fatal("running review has no stop control")
			}
			if err := d.StopDelegation(run.ID); err != nil {
				t.Fatal(err)
			}
		}
	}
	select {
	case err := <-results:
		if err != errCheckStopped {
			t.Fatalf("review returned %v", err)
		}
	case <-ctx.Done():
		t.Fatal("stopped review still holds subprocess pipes open")
	}
	for _, run := range d.DelegationList() {
		if run.Running != (run.Role == "tests") {
			t.Fatalf("unexpected state: %+v", run)
		}
	}
	cancel()
	<-results
}

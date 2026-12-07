package daemon

import (
	"io"
	"log/slog"
	"strings"
	"testing"
	"time"

	"github.com/tomasweigenast/better-code/internal/ipc"
	"github.com/tomasweigenast/better-code/internal/live"
	"github.com/tomasweigenast/better-code/internal/plan"
)

func TestPermissionPendingSetAndCleared(t *testing.T) {
	t.Setenv("BC_HOME", t.TempDir())
	d := New(slog.New(slog.NewTextHandler(io.Discard, nil)))
	id, err := d.NewSession(t.TempDir(), []string{"cat"}, 0, 0)
	if err != nil {
		t.Fatal(err)
	}
	defer d.Kill(id)
	ch, cancel := d.Subscribe()
	defer cancel()

	d.onHook(ipc.Request{ID: id, Event: "PermissionRequest", Payload: []byte(`{"tool_name":"Bash","tool_input":{"command":"rm -rf build"}}`)})
	if e := <-ch; e.Name != "PermissionRequest" {
		t.Fatal(e.Name)
	}
	ls := d.LiveStates()[id]
	if ls.Permission == nil || ls.Permission.Summary != "rm -rf build" {
		t.Fatalf("%+v", ls)
	}
	// The generic permission notification is marked as a duplicate.
	d.onHook(ipc.Request{ID: id, Event: "Notification", Payload: []byte(`{"message":"Claude needs your permission to use Bash","notification_type":"permission_prompt"}`)})
	if e := <-ch; e.Name != "Notification" || !strings.Contains(string(e.Payload), `"bc_duplicate":true`) {
		t.Fatalf("%s %s", e.Name, e.Payload)
	}
	// Live-only events are not published.
	d.onHook(ipc.Request{ID: id, Event: "PreToolUse", Payload: []byte(`{"tool_name":"Read"}`)})
	select {
	case e := <-ch:
		t.Fatalf("published %s", e.Name)
	case <-time.After(50 * time.Millisecond):
	}
	d.onHook(ipc.Request{ID: id, Event: "PermissionRequest", Payload: []byte(`{"tool_name":"Bash","tool_input":{"command":"ls"}}`)})
	<-ch
	if err := d.Raw(id, []byte{'\r'}); err != nil {
		t.Fatal(err)
	}
	if ls := d.LiveStates()[id]; ls.Permission != nil {
		t.Fatal("enter did not clear the pending permission")
	}
}

func TestParseDiffStat(t *testing.T) {
	d := parseDiffStat(" a.go | 3 ++-\n b.go | 4 ++++\n 2 files changed, 6 insertions(+), 1 deletion(-)\n")
	if d == nil || d.Files != 2 || d.Added != 6 || d.Removed != 1 {
		t.Fatalf("%+v", d)
	}
	if parseDiffStat("") != nil {
		t.Fatal("empty diff")
	}
}

func TestPlanSummary(t *testing.T) {
	t0 := time.Unix(1000, 0)
	s := &plan.State{ID: "p1", Plan: &plan.Plan{Title: "Demo"}, Stages: map[string]*plan.StageState{
		"a": {Status: plan.Done, Session: "s1", Started: t0, Ended: t0.Add(time.Minute), Attempts: 1},
		"b": {Status: plan.Done, Session: "s2", Started: t0.Add(time.Minute), Ended: t0.Add(5 * time.Minute), Attempts: 2},
	}}
	got := PlanSummary(s, map[string]live.Session{"s1": {Cost: 0.5}, "s2": {Cost: 1, OutputTokens: 3000}})
	for _, want := range []string{"p1 — Demo", "2 stages", "took 5m0s", "cost $1.50", "3k tokens", "retried: b (2)"} {
		if !strings.Contains(got, want) {
			t.Fatalf("%q lacks %q", got, want)
		}
	}
}

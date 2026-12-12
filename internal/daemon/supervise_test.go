package daemon

import (
	"context"
	"errors"
	"io"
	"log/slog"
	"os"
	"path/filepath"
	"strings"
	"testing"
	"time"

	"github.com/tomasweigenast/better-code/internal/delegation"
	"github.com/tomasweigenast/better-code/internal/workflow"
)

const superviseBackends = `backends:
  hang:
    command: sh
    args: [-c, 'echo trabajando; sleep 60 & wait']
    idle_timeout: 300ms
  blocked:
    command: sh
    args: [-c, 'echo trabajando; sleep 60 & wait']
  echo:
    command: cat
`

func superviseDaemon(t *testing.T) *Daemon {
	t.Helper()
	t.Setenv("BC_HOME", t.TempDir())
	d := New(slog.New(slog.NewTextHandler(io.Discard, nil)))
	if err := os.WriteFile(filepath.Join(d.Store.Home, "backends.yml"), []byte(superviseBackends), 0o600); err != nil {
		t.Fatal(err)
	}
	return d
}

type runResult struct {
	out string
	err error
}

func startCheck(t *testing.T, ctx context.Context, d *Daemon, backend string) <-chan runResult {
	t.Helper()
	res := make(chan runResult, 1)
	dir := t.TempDir()
	go func() {
		out, err := d.delegateAgent(ctx, workflow.Delegation{Role: "review", Brief: "REVISAR X", Dir: dir,
			Session: "parent", Agent: workflow.AgentSpec{Backend: backend}})
		res <- runResult{out, err}
	}()
	return res
}

// waitRun polls the delegation list until ok matches a run.
func waitRun(t *testing.T, ctx context.Context, d *Daemon, ok func(delegation.Info) bool) delegation.Info {
	t.Helper()
	for {
		for _, r := range d.DelegationList() {
			if ok(r) {
				return r
			}
		}
		select {
		case <-ctx.Done():
			t.Fatalf("timed out: %+v", d.DelegationList())
		case <-time.After(20 * time.Millisecond):
		}
	}
}

func TestStalledCheckWaitsForAnotherAgent(t *testing.T) {
	d := superviseDaemon(t)
	ctx, cancel := context.WithTimeout(context.Background(), 10*time.Second)
	defer cancel()
	res := startCheck(t, ctx, d, "hang")
	run := waitRun(t, ctx, d, func(r delegation.Info) bool { return r.Waiting != "" })
	if !run.Running || !strings.Contains(run.Waiting, "stopped responding") {
		t.Fatalf("%+v", run)
	}
	if err := d.SwitchDelegation(run.ID, workflow.AgentSpec{Backend: "echo"}); err != nil {
		t.Fatal(err)
	}
	r := <-res
	if r.err != nil {
		t.Fatal(r.err)
	}
	// echo answers with its prompt: the handoff carrying the original brief.
	if !strings.Contains(r.out, "REVISAR X") || !strings.Contains(r.out, "hang") {
		t.Fatalf("no handoff: %q", r.out)
	}
	got := waitRun(t, ctx, d, func(r delegation.Info) bool { return r.ID == run.ID && !r.Running })
	if got.Backend != "echo" || len(got.Switches) != 1 || got.Waiting != "" {
		t.Fatalf("%+v", got)
	}
}

func TestSwitchRunningCheck(t *testing.T) {
	d := superviseDaemon(t)
	ctx, cancel := context.WithTimeout(context.Background(), 10*time.Second)
	defer cancel()
	res := startCheck(t, ctx, d, "blocked")
	run := waitRun(t, ctx, d, func(r delegation.Info) bool { return r.Running && r.Output > 0 })
	if err := d.SwitchDelegation(run.ID, workflow.AgentSpec{Backend: "echo"}); err != nil {
		t.Fatal(err)
	}
	r := <-res
	if r.err != nil || !strings.Contains(r.out, "REVISAR X") {
		t.Fatalf("%q %v", r.out, r.err)
	}
}

func TestStopStalledCheck(t *testing.T) {
	d := superviseDaemon(t)
	ctx, cancel := context.WithTimeout(context.Background(), 10*time.Second)
	defer cancel()
	res := startCheck(t, ctx, d, "hang")
	run := waitRun(t, ctx, d, func(r delegation.Info) bool { return r.Waiting != "" })
	if err := d.StopDelegation(run.ID); err != nil {
		t.Fatal(err)
	}
	if r := <-res; !errors.Is(r.err, errCheckStopped) {
		t.Fatalf("got %v", r.err)
	}
}

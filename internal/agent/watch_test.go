package agent

import (
	"context"
	"os/exec"
	"strings"
	"testing"
	"time"

	"github.com/tomasweigenast/better-code/internal/tlog"
)

func shExec(t *testing.T, id, script string) Exec {
	t.Helper()
	sh, err := exec.LookPath("sh")
	if err != nil {
		t.Skip("no sh")
	}
	return Exec{ID: id, Spec: ExecSpec{Command: sh, Args: []string{"-c", script}}}
}

func TestWatchStopsSilentRun(t *testing.T) {
	e := shExec(t, "hang", "echo start; exec sleep 30")
	start := time.Now()
	_, err := e.Run(context.Background(), Request{IdleTimeout: 300 * time.Millisecond, ProcessGroup: true})
	u, ok := AsUnavailable(err)
	if !ok || u.Kind != Stalled || u.Backend != "hang" {
		t.Fatalf("want stalled, got %v", err)
	}
	if time.Since(start) > 10*time.Second {
		t.Fatal("took too long")
	}
}

func TestWatchUsageLimit(t *testing.T) {
	old := UsageGrace
	UsageGrace = 200 * time.Millisecond
	defer func() { UsageGrace = old }()
	e := shExec(t, "limited", `echo "Claude AI usage limit reached, resets at 5pm" >&2; exec sleep 30`)
	_, err := e.Run(context.Background(), Request{IdleTimeout: time.Hour, ProcessGroup: true})
	u, ok := AsUnavailable(err)
	if !ok || u.Kind != UsageLimit || !strings.Contains(u.Detail, "usage limit") {
		t.Fatalf("want usage limit, got %v", err)
	}
}

func TestWatchUsageLimitOnExit(t *testing.T) {
	e := shExec(t, "limited", `echo "429 Too Many Requests" >&2; exit 1`)
	_, err := e.Run(context.Background(), Request{})
	if u, ok := AsUnavailable(err); !ok || u.Kind != UsageLimit {
		t.Fatalf("want usage limit, got %v", err)
	}
}

func TestWatchIgnoresQuotedLimitWhileWorking(t *testing.T) {
	old := UsageGrace
	UsageGrace = 300 * time.Millisecond
	defer func() { UsageGrace = old }()
	// The agent mentions a rate limit but keeps writing, then answers.
	e := shExec(t, "busy", `echo "the API returns 429 on rate limit exceeded"; for i in 1 2 3 4 5 6; do sleep 0.1; echo working; done; echo done`)
	ans, err := e.Run(context.Background(), Request{IdleTimeout: time.Hour})
	if err != nil || !strings.HasSuffix(ans, "done") {
		t.Fatalf("got %q, %v", ans, err)
	}
}

func TestWatchSkipsSilentStructuredBackends(t *testing.T) {
	e := shExec(t, "json", `sleep 0.5; echo '{"response":"ok"}'`)
	e.Spec.Response = ResponseSpec{Format: "json", Pointer: "/response"}
	ans, err := e.Run(context.Background(), Request{IdleTimeout: 100 * time.Millisecond})
	if err != nil || ans != "ok" {
		t.Fatalf("got %q, %v", ans, err)
	}
}

func TestChainStallPolicy(t *testing.T) {
	hang := shExec(t, "hang", "echo 'tocando archivos'; exec sleep 30")
	next := shExec(t, "next", "cat")
	chain := Chain{hang, next}
	r := Request{Brief: "BRIEF ORIGINAL", IdleTimeout: 300 * time.Millisecond, ProcessGroup: true}

	r.OnStall = StallAsk
	if _, err := chain.Run(context.Background(), r); err == nil {
		t.Fatal("ask must not fall back")
	} else if _, ok := AsUnavailable(err); !ok {
		t.Fatalf("want unavailable, got %v", err)
	}

	r.OnStall = StallFail
	if _, err := chain.Run(context.Background(), r); err == nil {
		t.Fatal("fail must not fall back")
	}

	r.OnStall = "" // bc delegate and older callers: the fallback takes over
	ans, err := chain.Run(context.Background(), r)
	if err != nil {
		t.Fatal(err)
	}
	// next echoes its prompt: the handoff with the original brief.
	if !strings.Contains(ans, "BRIEF ORIGINAL") || !strings.Contains(ans, "hang") {
		t.Fatalf("fallback did not get the handoff: %q", ans)
	}
}

func TestRecorderAndHandoff(t *testing.T) {
	rec := &Recorder{}
	w := &watcher{rec: rec}
	w.Emit(tlogAgent("primer paso"))
	w.Emit(tlogTool("Edit: main.go"))
	b := HandoffBrief(Handoff{Brief: "hacer X", From: "codex", Reason: "usage limit"}, rec)
	for _, want := range []string{"hacer X", "codex", "usage limit", "primer paso", "Edit: main.go"} {
		if !strings.Contains(b, want) {
			t.Fatalf("handoff misses %q:\n%s", want, b)
		}
	}
}

func tlogAgent(s string) tlog.Entry { return tlog.Entry{Kind: tlog.KindAgent, Text: s} }
func tlogTool(s string) tlog.Entry  { return tlog.Entry{Kind: tlog.KindTool, Text: s} }

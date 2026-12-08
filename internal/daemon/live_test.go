package daemon

import (
	"io"
	"log/slog"
	"net/http"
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
	id, err := d.NewSession(t.TempDir(), "", []string{"cat"}, 0, 0)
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

func TestOTelEnv(t *testing.T) {
	env := otelEnv([]string{"PATH=/bin"}, "http://127.0.0.1:1234", "abc")
	joined := strings.Join(env, "\n")
	for _, w := range []string{"CLAUDE_CODE_ENABLE_TELEMETRY=1", "OTEL_EXPORTER_OTLP_PROTOCOL=http/json",
		"OTEL_EXPORTER_OTLP_ENDPOINT=http://127.0.0.1:1234", "OTEL_RESOURCE_ATTRIBUTES=bc.session_id=abc"} {
		if !strings.Contains(joined, w) {
			t.Fatalf("missing %s in %s", w, joined)
		}
	}
	if otelEnv([]string{"OTEL_METRICS_EXPORTER=console"}, "http://x", "abc") != nil {
		t.Fatal("overrode the user's OTEL settings")
	}
	if otelEnv(nil, "", "abc") != nil {
		t.Fatal("env without a receiver")
	}
}

func TestOTelFeedsLive(t *testing.T) {
	t.Setenv("BC_HOME", t.TempDir())
	d := New(slog.New(slog.NewTextHandler(io.Discard, nil)))
	u := d.otelURL()
	if u == "" {
		t.Fatal("no receiver")
	}
	id, err := d.NewSession(t.TempDir(), "", []string{"cat"}, 0, 0)
	if err != nil {
		t.Fatal(err)
	}
	defer d.Kill(id)
	ch, cancel := d.Subscribe()
	defer cancel()
	// Claude's session id is learned from a hook payload.
	d.onHook(ipc.Request{ID: id, Event: "SessionStart", Payload: []byte(`{"session_id":"claude-9"}`)})
	<-ch
	post := func(path, body string) {
		resp, err := http.Post(u+path, "application/json", strings.NewReader(body))
		if err != nil {
			t.Fatal(err)
		}
		resp.Body.Close()
	}
	post("/v1/metrics", `{"resourceMetrics":[{"resource":{"attributes":[{"key":"bc.session_id","value":{"stringValue":"`+id+`"}}]},"scopeMetrics":[{"metrics":[
{"name":"claude_code.cost.usage","sum":{"aggregationTemporality":1,"dataPoints":[{"asDouble":0.5}]}},
{"name":"claude_code.token.usage","sum":{"aggregationTemporality":1,"dataPoints":[{"asInt":"10","attributes":[{"key":"type","value":{"stringValue":"input"}}]}]}}]}]}]}`)
	post("/v1/logs", `{"resourceLogs":[{"resource":{"attributes":[]},"scopeLogs":[{"logRecords":[
{"body":{"stringValue":"claude_code.tool_decision"},"attributes":[{"key":"session.id","value":{"stringValue":"claude-9"}},{"key":"tool_name","value":{"stringValue":"Bash"}},{"key":"decision","value":{"stringValue":"reject"}},{"key":"source","value":{"stringValue":"user_reject"}}]},
{"body":{"stringValue":"claude_code.api_error"},"attributes":[{"key":"session.id","value":{"stringValue":"claude-9"}},{"key":"error","value":{"stringValue":"overloaded"}}]}]}]}]}`)
	ls := d.LiveStates()[id]
	if ls.Cost != 0.5 || ls.InputTokens != 10 {
		t.Fatalf("%+v", ls)
	}
	if ls.Decision == nil || ls.Decision.Tool != "Bash" || ls.Decision.Source != "user_reject" || ls.Error == "" {
		t.Fatalf("%+v", ls)
	}
	seen := map[string]bool{}
	for len(seen) < 2 {
		select {
		case e := <-ch:
			seen[e.Name] = true
			if e.Name == "Notification" && !strings.Contains(string(e.Payload), `"bc_api_error":true`) {
				t.Fatal(string(e.Payload))
			}
		case <-time.After(time.Second):
			t.Fatalf("events %v", seen)
		}
	}
}

package workflow

import (
	"context"
	"encoding/json"
	"errors"
	"log/slog"
	"os"
	"path/filepath"
	"strings"
	"sync"
	"testing"
	"time"

	"github.com/tomasweigenast/better-code/internal/events"
)

func kinds(as []Action) []ActionKind {
	var k []ActionKind
	for _, a := range as {
		k = append(k, a.Kind)
	}
	return k
}

func TestConfigDefaultsAndOverride(t *testing.T) {
	c, err := Parse([]byte(""))
	if err != nil || c.OnDone != OnDoneAsk || len(c.Pipeline) != 2 || c.Limits.MaxReviewRounds != 2 {
		t.Fatalf("defaults: %+v %v", c, err)
	}
	c, err = Parse([]byte("pipeline: [review]\non_done: auto\nlimits: {max_review_rounds: 1}\n"))
	if err != nil || c.OnDone != OnDoneAuto || len(c.Pipeline) != 1 || len(c.AfterApproval) != 3 {
		t.Fatalf("override: %+v %v", c, err)
	}
	for _, bad := range []string{"pipeline: [lint]", "on_done: maybe", "after_approval: [push]", "nope: 1"} {
		if _, err := Parse([]byte(bad)); err == nil {
			t.Errorf("%q should fail", bad)
		}
	}
	if !strings.Contains(Default().Commit(), "push, tag, merge") {
		t.Error("commit prompt should mention hold")
	}
}

func TestParseFindings(t *testing.T) {
	r, n, i := ParseFindings("- RISK a.go:3 bug\n* **NIT** x\nINFO y\ntexto RISK no cuenta")
	if r != 1 || n != 1 || i != 1 {
		t.Fatalf("%d %d %d", r, n, i)
	}
	if r, _, _ := ParseFindings("SIN HALLAZGOS"); r != 0 {
		t.Fatal("clean answer")
	}
	if !testsFailed("x\nRESULTADO: FALLA") || testsFailed("RESULTADO: OK") || testsFailed("nada") {
		t.Fatal("testsFailed")
	}
}

func TestMachineAskFlow(t *testing.T) {
	m := NewMachine(Default())
	if k := kinds(m.Begin("hacé X")); len(k) != 1 || k[0] != Inject {
		t.Fatal(k)
	}
	acts := m.Stop("listo")
	if m.State != Checking || acts[1].Kind != Delegate || acts[1].Role != "review" {
		t.Fatalf("%v %+v", m.State, acts)
	}
	m.Result("review", "SIN HALLAZGOS", nil)
	if m.State != Checking {
		t.Fatal("tests stage expected", m.State)
	}
	acts = m.Result("tests", "RESULTADO: OK", nil)
	if m.State != AwaitingApproval || !acts[0].Ask {
		t.Fatalf("%v %+v", m.State, acts)
	}
	acts = m.Approve()
	if m.State != Committing || acts[1].Kind != Inject {
		t.Fatalf("%v %+v", m.State, acts)
	}
	if acts = m.Stop("commiteado"); m.State != Clearing || acts[0].Kind != ClearCtx {
		t.Fatalf("%v %+v", m.State, acts)
	}
	if acts = m.Cleared(); m.State != Idle || acts[0].Kind != Next {
		t.Fatalf("%v %+v", m.State, acts)
	}
	if acts = m.NextPrompt("", false); m.State != Idle || acts[0].Kind != Notify {
		t.Fatal("empty queue")
	}
}

func TestMachineAutoApprovesOnlyWithoutRisk(t *testing.T) {
	cfg := Default()
	cfg.OnDone, cfg.Pipeline, cfg.Limits.MaxReviewRounds = OnDoneAuto, []string{"review"}, 1
	m := NewMachine(cfg)
	m.Begin("p")
	m.Stop("ok")
	acts := m.Result("review", "NIT a.go:1 feo", nil)
	if m.State != Committing {
		t.Fatalf("auto-approve with only NIT: %v %+v", m.State, acts)
	}

	m = NewMachine(cfg)
	m.Begin("p")
	m.Stop("ok")
	acts = m.Result("review", "RISK a.go:1 bug", nil)
	if m.State != Fixing || acts[len(acts)-1].Kind != Inject {
		t.Fatalf("fix round: %v %+v", m.State, acts)
	}
	m.Stop("arreglado")
	acts = m.Result("review", "RISK a.go:1 sigue", nil)
	if m.State != AwaitingApproval || !acts[len(acts)-1].Ask {
		t.Fatalf("RISK must block auto-approval: %v %+v", m.State, acts)
	}
	if acts = m.Reject("hacelo distinto"); m.State != Fixing || !strings.Contains(acts[0].Text, "distinto") {
		t.Fatalf("%v %+v", m.State, acts)
	}
}

func TestMachineIgnoresOutOfState(t *testing.T) {
	m := NewMachine(Default())
	if m.Stop("x") != nil || m.Approve() != nil || m.Cleared() != nil || m.Result("review", "", nil) != nil {
		t.Fatal("idle machine must ignore inputs")
	}
	m.Begin("p")
	m.Stop("x")
	if m.Result("tests", "", nil) != nil {
		t.Fatal("stale result for another stage must be ignored")
	}
	if acts := m.Result("review", "", errors.New("boom")); m.State != AwaitingApproval || !acts[0].Ask {
		t.Fatal("delegate error must ask")
	}
}

func TestQueue(t *testing.T) {
	q := Queue{Dir: filepath.Join(t.TempDir(), "q")}
	if _, _, ok, err := q.Pop(); ok || err != nil {
		t.Fatal("empty pop")
	}
	a, _ := q.Add("primero\ncuerpo")
	time.Sleep(2 * time.Millisecond)
	b, _ := q.Add("segundo")
	if _, err := q.Add("  "); err == nil {
		t.Fatal("empty add")
	}
	names, _ := q.List()
	if len(names) != 2 || names[0] != a || names[1] != b {
		t.Fatal(names)
	}
	name, text, ok, _ := q.Pop()
	if !ok || name != a || text != "primero\ncuerpo" {
		t.Fatal(name, text)
	}
	if _, err := os.Stat(filepath.Join(q.Dir, "done", a)); err != nil {
		t.Fatal("consumed prompt should move to done/")
	}
	if names, _ = q.List(); len(names) != 1 {
		t.Fatal(names)
	}
}

type fakeHost struct {
	mu    sync.Mutex
	sent  []string
	pub   []events.Event
	notes chan Notice
}

func (h *fakeHost) Send(id, text string, enter bool) error {
	h.mu.Lock()
	h.sent = append(h.sent, text)
	h.mu.Unlock()
	return nil
}
func (h *fakeHost) Publish(e events.Event) {
	var n Notice
	_ = json.Unmarshal(e.Payload, &n)
	h.notes <- n
}
func (h *fakeHost) Subscribe() (<-chan events.Event, func()) { return nil, func() {} }
func (h *fakeHost) Sent() []string {
	h.mu.Lock()
	defer h.mu.Unlock()
	return append([]string(nil), h.sent...)
}

func waitFor(t *testing.T, what string, cond func() bool) {
	t.Helper()
	for i := 0; i < 300; i++ {
		if cond() {
			return
		}
		time.Sleep(10 * time.Millisecond)
	}
	t.Fatal("timeout waiting for", what)
}

func TestEngineEndToEnd(t *testing.T) {
	dir := t.TempDir()
	st := Store{Home: t.TempDir()}
	cfg := Default()
	cfg.Pipeline = []string{"review"}
	cfg.Checks = map[string]AgentSpec{"review": {Backend: "opencode", Model: "m"}}
	if err := st.Save(dir, cfg); err != nil {
		t.Fatal(err)
	}
	q := st.Queue(dir)
	_, _ = q.Add("prompt uno")
	_, _ = q.Add("prompt dos")

	h := &fakeHost{notes: make(chan Notice, 64)}
	del := func(ctx context.Context, d Delegation) (string, error) {
		if !strings.Contains(d.Brief, "prompt uno") && !strings.Contains(d.Brief, "prompt dos") {
			t.Errorf("brief should carry the prompt: %q", d.Brief)
		}
		if d.Agent.Backend != "opencode" || d.Agent.Model != "m" || d.Role != "review" {
			t.Errorf("checks config must reach the delegate: %+v", d)
		}
		return "SIN HALLAZGOS", nil
	}
	e := NewEngine(h, del, st, slog.New(slog.NewTextHandler(os.Stderr, nil)))
	e.ClearTimeout, e.Settle = time.Hour, 0

	if _, err := e.Start("s1", dir); err != nil {
		t.Fatal(err)
	}
	if got := h.Sent(); len(got) != 1 || !strings.HasPrefix(got[0], "prompt uno\n") {
		t.Fatal(got)
	}
	ev := func(name, payload string) events.Event {
		return events.Event{SessionID: "s1", Name: name, Payload: json.RawMessage(payload)}
	}
	e.Handle(ev("Stop", `{"last_assistant_message":"todavía trabajando"}`))
	if got := e.State("s1"); got != WaitingConfirmation {
		t.Fatalf("incomplete turn: %s", got)
	}
	if err := e.Approve("s1"); err == nil {
		t.Fatal("an incomplete turn cannot be approved")
	}
	e.Handle(ev("Stop", `{"last_assistant_message":"duplicate\nBC_READY"}`))
	if got := e.State("s1"); got != WaitingConfirmation {
		t.Fatalf("duplicate stop: %s", got)
	}
	e.Handle(ev("UserPromptSubmit", `{"prompt":"seguí trabajando"}`))
	e.Handle(ev("Stop", `{"last_assistant_message":"hecho\nBC_READY"}`))
	waitFor(t, "approval request", func() bool { return strings.HasPrefix(e.Status("s1"), "workflow: awaiting_approval") })
	if err := e.Approve("s1"); err != nil {
		t.Fatal(err)
	}
	if got := h.Sent(); len(got) != 2 || !strings.Contains(got[1], "Conventional Commits") {
		t.Fatal(got)
	}
	e.Handle(ev("UserPromptSubmit", `{"prompt":"commit"}`))
	e.Handle(ev("Stop", `{}`)) // commit finished -> /clear
	if got := h.Sent(); got[len(got)-1] != "/clear" {
		t.Fatal(got)
	}
	e.Handle(ev("SessionStart", `{"source":"clear"}`)) // -> next prompt
	if got := h.Sent(); !strings.HasPrefix(got[len(got)-1], "prompt dos\n") {
		t.Fatal(got)
	}
	if err := e.Approve("s1"); err == nil {
		t.Fatal("approve while running must fail")
	}
	e.Handle(ev("SessionEnd", `{"reason":"other"}`))
	if !strings.Contains(e.Status("s1"), "no armado") {
		t.Fatal("session end must disarm")
	}
}

func TestFollowUpAfterBlockingChecks(t *testing.T) {
	cfg := Default()
	cfg.Pipeline = []string{"review"}
	cfg.OnDone = OnDoneAuto
	cfg.Limits.MaxReviewRounds = 0
	cfg.AfterApproval = []string{"commit"}
	h := &fakeHost{notes: make(chan Notice, 64)}
	checks := make(chan Delegation, 2)
	delegate := func(_ context.Context, d Delegation) (string, error) {
		checks <- d
		return "RISK unresolved finding", nil
	}
	dir := t.TempDir()
	e := NewEngine(h, delegate, Store{Home: t.TempDir()}, slog.Default())
	arm := func(id string) {
		t.Helper()
		if err := e.ArmWith(
			id, dir, dir, cfg, nil, nil, nil, nil,
		); err != nil {
			t.Fatal(err)
		}
		t.Cleanup(func() { e.Disarm(id) })
	}
	arm("stage")
	if err := e.Begin("stage", "original task"); err != nil {
		t.Fatal(err)
	}
	hook := func(name, payload string) {
		e.Handle(events.Event{SessionID: "stage", Name: name, Payload: json.RawMessage(payload)})
	}
	hook("Stop", `{"last_assistant_message":"first result\nBC_READY"}`)
	waitFor(t, "blocking approval", func() bool { return e.Approvals()["stage"].Reason == blockingFindings })
	<-checks
	for _, payload := range []string{`{}`, `{"prompt":"  "}`, `{"prompt":"/compact"}`} {
		hook("UserPromptSubmit", payload)
		if e.Approvals()["stage"].Reason != blockingFindings {
			t.Fatal("empty submissions and maintenance commands should keep the approval")
		}
	}
	hook("UserPromptSubmit", `{"prompt":"first follow-up"}`)
	if e.State("stage") != Continuing || e.Approvals()["stage"].Reason != "" {
		t.Fatal("follow-up should withdraw the old approval")
	}
	if err := e.Approve("stage"); err == nil {
		t.Fatal("withdrawn approval was accepted")
	}
	hook("Stop", `{"last_assistant_message":"follow-up result"}`)
	first := e.CheckDecisions()["stage"]
	if first == "" || len(checks) != 0 || len(h.Sent()) != 1 {
		t.Fatal("turn should wait for a decision without running checks or sending another prompt")
	}
	hook("UserPromptSubmit", `{"prompt":"second follow-up"}`)
	if err := e.DecideChecks("stage", first, true); err == nil {
		t.Fatal("a new message should invalidate the previous checks decision")
	}
	hook("Stop", `{"last_assistant_message":"latest result\nBC_READY"}`)
	second := e.CheckDecisions()["stage"]
	if second == "" || second == first {
		t.Fatal("expected a fresh decision for the second turn")
	}
	if err := e.DecideChecks("stage", second, true); err != nil {
		t.Fatal(err)
	}
	waitFor(t, "checks on the new turn", func() bool { return e.Approvals()["stage"].Reason == blockingFindings })
	d := <-checks
	for _, want := range []string{"original task", "second follow-up", "latest result"} {
		if !strings.Contains(d.Brief, want) {
			t.Errorf("check brief is missing %q", want)
		}
	}
	if d.Group != 0 || d.Round != 0 {
		t.Fatalf("expected a fresh pipeline, got group %d round %d", d.Group, d.Round)
	}
	if err := e.DecideChecks("stage", second, true); err == nil {
		t.Fatal("accepted a duplicate decision")
	}

	hook("UserPromptSubmit", `{"prompt":"another follow-up"}`)
	hook("Stop", `{"last_assistant_message":"final result"}`)
	pending := e.get("stage").m.Progress()
	arm("resumed")
	if err := e.Resume("resumed", "original task", "continue", pending); err != nil {
		t.Fatal(err)
	}
	if got := e.CheckDecisions()["resumed"]; got == "" || got != pending.CheckDecision {
		t.Fatal("recovery should restore the pending decision")
	}
	if err := e.DecideChecks("resumed", pending.CheckDecision, false); err != nil {
		t.Fatal(err)
	}
	if got := e.Approvals()["resumed"].Reason; got != checksSkipped {
		t.Fatalf("skipping requires a fresh approval even with auto-approval, got %q", got)
	}
	skipped := e.get("resumed").m.Progress()
	arm("resumed-skipped")
	if err := e.Resume("resumed-skipped", "original task", "continue", skipped); err != nil {
		t.Fatal(err)
	}
	if e.Approvals()["resumed-skipped"].Reason != checksSkipped || len(checks) != 0 || len(h.Sent()) != 1 {
		t.Fatal("recovery should restore manual approval without running checks")
	}
	if err := e.Approve("resumed-skipped"); err != nil {
		t.Fatal(err)
	}
	if e.State("resumed-skipped") != Committing || len(h.Sent()) != 2 {
		t.Fatal("fresh approval should run the configured commit step")
	}
}

func TestStore(t *testing.T) {
	st := Store{Home: t.TempDir()}
	a, b := t.TempDir(), t.TempDir()
	if st.ProjectDir(a) == st.ProjectDir(b) || st.ProjectDir(a) != st.ProjectDir(a) {
		t.Fatal("project dirs must be stable and unique per path")
	}
	if st.Exists(a) {
		t.Fatal("fresh project")
	}
	if c, err := st.Load(a); err != nil || c.OnDone != OnDoneAsk {
		t.Fatalf("defaults: %+v %v", c, err)
	}
	cfg := Default()
	cfg.OnDone, cfg.Pipeline, cfg.CommitPrompt = OnDoneAuto, []string{"tests"}, "commit ya"
	if err := st.Save(a, cfg); err != nil {
		t.Fatal(err)
	}
	got, err := st.Load(a)
	if err != nil || got.OnDone != OnDoneAuto || len(got.Pipeline) != 1 || got.CommitPrompt != "commit ya" || !st.Exists(a) {
		t.Fatalf("roundtrip: %+v %v", got, err)
	}
	if ents, _ := os.ReadDir(a); len(ents) != 0 {
		t.Fatal("nothing may be written in the project", ents)
	}
	bad := Default()
	bad.OnDone = "x"
	if st.Save(a, bad) == nil {
		t.Fatal("invalid config must not save")
	}
	if ps, _ := st.Projects(); len(ps) != 1 {
		t.Fatal(ps)
	}
}

type ctxHost struct {
	*fakeHost
	used float64
}

func (h ctxHost) ContextUsed(string) float64 { return h.used }

func TestEngineCompactsWhileChecksRun(t *testing.T) {
	for _, tc := range []struct {
		name string
		used float64
		cmp  Compact
		want bool
	}{
		{"under threshold", 30, Compact{Threshold: 50}, false},
		{"over threshold", 80, Compact{Threshold: 50}, true},
		{"always", 0, Compact{AfterSteps: true}, true},
		{"off", 99, Compact{}, false},
	} {
		t.Run(tc.name, func(t *testing.T) {
			dir := t.TempDir()
			st := Store{Home: t.TempDir()}
			cfg := Default()
			cfg.Pipeline, cfg.Compact = []string{"review"}, tc.cmp
			if err := st.Save(dir, cfg); err != nil {
				t.Fatal(err)
			}
			_, _ = st.Queue(dir).Add("p")
			h := ctxHost{&fakeHost{notes: make(chan Notice, 64)}, tc.used}
			del := func(ctx context.Context, d Delegation) (string, error) { return "SIN HALLAZGOS", nil }
			e := NewEngine(h, del, st, slog.New(slog.NewTextHandler(os.Stderr, nil)))
			e.ClearTimeout, e.Settle = time.Hour, 0
			if _, err := e.Start("s1", dir); err != nil {
				t.Fatal(err)
			}
			e.Handle(events.Event{SessionID: "s1", Name: "Stop", Payload: json.RawMessage(`{"last_assistant_message":"BC_READY"}`)})
			waitFor(t, "approval", func() bool { return strings.HasPrefix(e.Status("s1"), "workflow: awaiting_approval") })
			got := false
			for _, s := range h.Sent() {
				got = got || strings.HasPrefix(s, "/compact ")
			}
			if got != tc.want {
				t.Fatalf("compact sent = %v, want %v (%q)", got, tc.want, h.Sent())
			}
		})
	}
}

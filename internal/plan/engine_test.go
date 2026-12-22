package plan

import (
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"log/slog"
	"os"
	"os/exec"
	"path/filepath"
	"strings"
	"sync"
	"sync/atomic"
	"testing"
	"time"

	"github.com/tomasweigenast/better-code/internal/ask"
	"github.com/tomasweigenast/better-code/internal/events"
	"github.com/tomasweigenast/better-code/internal/workflow"
)

type fakeHost struct {
	gone string // Send to this session fails
	opts map[string]SessionOpts
	bus  *events.Bus
	mu   sync.Mutex
	// sessions started for session stages: id -> dir
	sessions map[string]string
	done     map[string]chan struct{}
	sent     map[string][]string
	n        int
}

func newFakeHost() *fakeHost {
	return &fakeHost{bus: events.NewBus(), sessions: map[string]string{}, done: map[string]chan struct{}{}, sent: map[string][]string{}, opts: map[string]SessionOpts{}}
}

func (h *fakeHost) Publish(e events.Event)                   { h.bus.Publish(e) }
func (h *fakeHost) Broadcast(e events.Event)                 { h.bus.Publish(e) }
func (h *fakeHost) Subscribe() (<-chan events.Event, func()) { return h.bus.Subscribe() }
func (h *fakeHost) StartSession(dir string, o SessionOpts, out io.Writer) (string, <-chan struct{}, error) {
	h.mu.Lock()
	defer h.mu.Unlock()
	h.n++
	id := fmt.Sprintf("s%d", h.n)
	h.sessions[id] = dir
	h.opts[id] = o
	h.done[id] = make(chan struct{})
	if out != nil {
		fmt.Fprintf(out, "claude --model %s\n", o.Model)
	}
	if o.Resume {
		fmt.Fprintf(out, "claude --resume %s\n", o.ClaudeID)
	}
	return id, h.done[id], nil
}
func (h *fakeHost) Send(id, text string, enter bool) error {
	h.mu.Lock()
	defer h.mu.Unlock()
	if id == h.gone && id != "" {
		return fmt.Errorf("session %s has exited", id)
	}
	h.sent[id] = append(h.sent[id], text)
	return nil
}
func (h *fakeHost) Sent(id string) []string {
	h.mu.Lock()
	defer h.mu.Unlock()
	return append([]string(nil), h.sent[id]...)
}
func (h *fakeHost) Kill(id string) error {
	h.mu.Lock()
	defer h.mu.Unlock()
	if ch, ok := h.done[id]; ok {
		select {
		case <-ch:
		default:
			close(ch)
		}
	}
	return nil
}
func (h *fakeHost) session(dirSuffix string) (string, string) {
	h.mu.Lock()
	defer h.mu.Unlock()
	for id, d := range h.sessions {
		if strings.HasSuffix(d, dirSuffix) {
			return id, d
		}
	}
	return "", ""
}

func gitRepo(t *testing.T) string {
	t.Helper()
	if _, err := exec.LookPath("git"); err != nil {
		t.Skip("no git")
	}
	dir := t.TempDir()
	for _, args := range [][]string{
		{"init", "-q", "-b", "main"},
		{"config", "user.email", "t@t"}, {"config", "user.name", "t"}, {"config", "commit.gpgsign", "false"},
		{"commit", "-q", "--allow-empty", "-m", "init"},
	} {
		if _, err := git(dir, args...); err != nil {
			t.Fatal(err)
		}
	}
	return dir
}

func waitFor(t *testing.T, what string, f func() bool) {
	t.Helper()
	for i := 0; i < 1000; i++ {
		if f() {
			return
		}
		time.Sleep(10 * time.Millisecond)
	}
	t.Fatal("timeout waiting for", what)
}

func setup(t *testing.T, del workflow.DelegateFunc) (*Engine, *fakeHost, *workflow.Engine, string) {
	t.Helper()
	repo := gitRepo(t)
	st := workflow.Store{Home: t.TempDir()}
	h := newFakeHost()
	log := slog.New(slog.NewTextHandler(io.Discard, nil))
	wf := workflow.NewEngine(h, del, st, log)
	wf.Settle = 0
	e := NewEngine(h, wf, del, st, log)
	ctx, cancel := context.WithCancel(context.Background())
	t.Cleanup(cancel)
	// A complete plan is still handed off: let it save before its dir goes.
	t.Cleanup(func() {
		waitFor(t, "handoffs settled", func() bool {
			e.handoffMu.Lock()
			defer e.handoffMu.Unlock()
			e.mu.Lock()
			defer e.mu.Unlock()
			for _, s := range e.plans {
				if st := s.Step(StepHandoff); st != nil && st.Status == StepPending {
					return false
				}
			}
			return true
		})
	})
	go wf.Run(ctx)
	go e.Run(ctx)
	time.Sleep(20 * time.Millisecond) // let both subscribe
	return e, h, wf, repo
}

// fakeDelegate implements stages by writing <stage>.txt (named in the brief's
// first line) and passes every check.
func fakeDelegate(_ context.Context, d workflow.Delegation) (string, error) {
	switch d.Role {
	case "implement":
		name := strings.Fields(d.Brief)[0]
		if d.Out != nil {
			fmt.Fprintln(d.Out, "escribiendo", name)
		}
		return "hecho\nBC_READY", os.WriteFile(filepath.Join(d.Dir, name+".txt"), []byte(name), 0o644)
	case "review":
		return "SIN HALLAZGOS", nil
	case "tests":
		return "RESULTADO: OK", nil
	case "commit":
		_, err := CommitAll(d.Dir, "agent commit")
		return "commiteado", err
	}
	return "", errors.New("unexpected role " + d.Role)
}

func mustParse(t *testing.T, y string) *Plan {
	t.Helper()
	p, err := Parse([]byte(y))
	if err != nil {
		t.Fatal(err)
	}
	return p
}

func TestEngineHeadlessPlan(t *testing.T) {
	started := make(chan struct{}, 2)
	release := make(chan struct{})
	del := func(ctx context.Context, d workflow.Delegation) (string, error) {
		if d.Role == "implement" && (strings.HasPrefix(d.Brief, "b\n") || strings.HasPrefix(d.Brief, "c\n")) {
			started <- struct{}{}
			select {
			case <-release:
			case <-ctx.Done():
				return "", ctx.Err()
			}
		}
		return fakeDelegate(ctx, d)
	}
	e, h, _, repo := setup(t, del)
	p := mustParse(t, `name: m9
max_parallel: 2
defaults: {executor: headless, checks: [review]}
stages:
- {id: A, prompt: a}
- {id: B, prompt: b, depends_on: [A]}
- {id: C, prompt: c, depends_on: [A], checks: [review, tests]}
- {id: gate, kind: checkpoint, depends_on: [B, C], checks: [review]}
`)
	s, err := e.Submit(repo, p, "main1", true)
	if err != nil {
		t.Fatal(err)
	}
	waitFor(t, "B and C implementing at the same time", func() bool { return len(started) == 2 })
	close(release)
	waitFor(t, "plan complete", func() bool {
		e.mu.Lock()
		defer e.mu.Unlock()
		return s.Complete()
	})
	// the checkpoint branch has every stage's work
	out, err := git(repo, "ls-tree", "--name-only", BranchName(s.ID, "gate"))
	if err != nil || strings.Join(strings.Fields(out), ",") != "a.txt,b.txt,c.txt" {
		t.Fatal(out, err)
	}
	if msg, _ := git(repo, "log", "-1", "--format=%s", BranchName(s.ID, "B")); msg != "agent commit" {
		t.Fatal("commit message:", msg)
	}
	waitFor(t, "merge prompt", func() bool { return len(h.Sent("main1")) == 1 })
	if m := h.Sent("main1")[0]; !strings.Contains(m, "bc/m9/A\n- bc/m9/B\n- bc/m9/C\n- bc/m9/gate") {
		t.Fatal(m)
	}
	b, _ := os.ReadFile(LogPath(s, "A"))
	if !strings.Contains(string(b), "escribiendo a") || !strings.Contains(string(b), "── review ──") {
		t.Fatal("log:", string(b))
	}
	if st, _ := e.Status(s.ID); !strings.Contains(st, "4 done") {
		t.Fatal(st)
	}
	// persisted and reloadable
	e2 := NewEngine(h, nil, nil, e.store, e.log)
	if err := e2.Load(); err != nil || e2.plans[s.ID] == nil || !e2.plans[s.ID].Complete() {
		t.Fatal("reload", err)
	}
	if err := e.Clean(s.ID); err != nil {
		t.Fatal(err)
	}
	if _, err := os.Stat(e.worktree(s, "A")); !os.IsNotExist(err) {
		t.Fatal("worktree must be removed")
	}
	if _, err := e.Submit(repo, mustParse(t, "name: m9\nstages:\n- {id: A, prompt: a}\n"), "", false); err != nil {
		t.Fatal(err)
	}
	if e.plans["m9-2"] == nil {
		t.Fatal("second plan with the same name gets a new id")
	}
}

func TestEngineApprovalFailureRetry(t *testing.T) {
	var fail atomic.Bool
	fail.Store(true)
	del := func(ctx context.Context, d workflow.Delegation) (string, error) {
		if d.Role == "implement" && strings.HasPrefix(d.Brief, "b\n") && fail.Load() {
			return "", errors.New("backend caído")
		}
		return fakeDelegate(ctx, d)
	}
	e, _, _, repo := setup(t, del)
	s, err := e.Submit(repo, mustParse(t, `name: p
defaults: {executor: headless, checks: [review]}
stages:
- {id: A, prompt: a, on_done: ask}
- {id: B, prompt: b, depends_on: [A]}
- {id: C, prompt: c, depends_on: [B]}
`), "", true)
	if err != nil {
		t.Fatal(err)
	}
	status := func(id string) Status {
		e.mu.Lock()
		defer e.mu.Unlock()
		return s.Stages[id].Status
	}
	waitFor(t, "approval", func() bool {
		e.mu.Lock()
		defer e.mu.Unlock()
		return s.Stages["A"].Phase == "awaiting_approval"
	})
	if err := e.Approve(s.ID, "B"); err == nil {
		t.Fatal("B is not running")
	}
	// channels approve by the stage's pseudo-session id
	sess := s.Stages["A"].Session
	if ok, err := e.DecideSession(sess, true, ""); !ok || err != nil {
		t.Fatal(ok, err)
	}
	waitFor(t, "B fails", func() bool { return status("B") == Failed })
	if status("C") != Blocked {
		t.Fatal("C must be blocked")
	}
	fail.Store(false)
	if err := e.Retry(s.ID, "B"); err != nil {
		t.Fatal(err)
	}
	waitFor(t, "complete", func() bool { return status("C") == Done })
}

func TestEngineSessionStage(t *testing.T) {
	e, h, wf, repo := setup(t, fakeDelegate)
	s, err := e.Submit(repo, mustParse(t, `name: s
stages:
- {id: A, prompt: implementá A, model: opus, checks: [review]}
`), "", true)
	if err != nil {
		t.Fatal(err)
	}
	var id, dir string
	waitFor(t, "session", func() bool { id, dir = h.session("/A"); return id != "" })
	ev := func(name, payload string) {
		h.Publish(events.Event{SessionID: id, Name: name, Payload: json.RawMessage(payload)})
	}
	time.Sleep(20 * time.Millisecond)
	if len(h.Sent(id)) != 0 {
		t.Fatal("must wait for SessionStart before the prompt")
	}
	ev("SessionStart", `{"source":"startup"}`)
	waitFor(t, "prompt", func() bool { return len(h.Sent(id)) == 1 })
	if got := h.Sent(id)[0]; !strings.HasPrefix(got, "implementá A\n") || !strings.Contains(got, "bc ask") {
		t.Fatal(h.Sent(id))
	}
	os.WriteFile(filepath.Join(dir, "a.go"), []byte("package a"), 0o644)
	ev("Stop", `{"last_assistant_message":"listo\nBC_READY"}`)
	// review passes, on_done auto -> commit prompt
	waitFor(t, "commit prompt", func() bool { return len(h.Sent(id)) == 2 })
	if !strings.Contains(h.Sent(id)[1], "etapa A") || wf.State(id) != workflow.Committing {
		t.Fatal(h.Sent(id), wf.State(id))
	}
	ev("UserPromptSubmit", `{"prompt":"commit"}`)
	ev("Stop", `{}`) // Claude "committed" (it didn't: the safety net commits)
	waitFor(t, "done", func() bool {
		e.mu.Lock()
		defer e.mu.Unlock()
		return s.Stages["A"].Status == Done
	})
	if out, _ := git(repo, "ls-tree", "--name-only", BranchName(s.ID, "A")); out != "a.go" {
		t.Fatal("safety-net commit:", out)
	}
	if wf.State(id) != "" {
		t.Fatal("session must be disarmed")
	}
	b, _ := os.ReadFile(LogPath(s, "A"))
	if !strings.Contains(string(b), "claude --model opus") {
		t.Fatal(string(b))
	}
}

func TestSnapshotIsACopy(t *testing.T) {
	e, _, _, repo := setup(t, fakeDelegate)
	p := mustParse(t, `name: snap
defaults: {executor: headless, checks: []}
stages:
- {id: A, prompt: a}
`)
	if _, err := e.Submit(repo, p, "", false); err != nil {
		t.Fatal(err)
	}
	snap := e.Snapshot()
	if len(snap) != 1 || snap[0].ID != "snap" || snap[0].Stages["A"].Status != Pending {
		t.Fatalf("%+v", snap)
	}
	snap[0].Stages["A"].Status = Failed
	if s, _ := e.Get("snap"); s.Stages["A"].Status != Pending {
		t.Fatal("snapshot must not alias engine state")
	}
}

// conflictDelegate makes stages A and B write different content to the same
// file, so C (depending on both) conflicts. The resolver asks once, then
// resolves using the answer.
func conflictDelegate(briefs *[]string, mu *sync.Mutex, eng func() *Engine) workflow.DelegateFunc {
	return func(ctx context.Context, d workflow.Delegation) (string, error) {
		switch d.Role {
		case "implement":
			name := strings.Fields(d.Brief)[0]
			if name == "c" {
				return "ok\nBC_READY", os.WriteFile(filepath.Join(d.Dir, "c.txt"), []byte("c"), 0o644)
			}
			return "ok\nBC_READY", os.WriteFile(filepath.Join(d.Dir, "shared.txt"), []byte(name+"\n"), 0o644)
		case "merge":
			mu.Lock()
			*briefs = append(*briefs, d.Brief)
			mu.Unlock()
			// What `bc ask` does from inside the run: ask, block, read the answer.
			e := eng()
			plan, stage, _, ok := e.StageAt(d.Dir, "")
			if !ok {
				return "", errors.New("StageAt did not find the merging stage")
			}
			q := e.Questions.Ask(ask.Question{Plan: plan, Stage: stage, Text: "¿a antes que b?"})
			a, err := e.Questions.Wait(ctx, q.ID)
			if err != nil {
				return "", err
			}
			if !strings.Contains(a, "a primero") {
				return "no entendí", nil // leaves the markers: bc retries
			}
			return "listo", os.WriteFile(filepath.Join(d.Dir, "shared.txt"), []byte("a\nb\n"), 0o644)
		case "commit":
			_, err := CommitAll(d.Dir, "agent commit")
			return "ok", err
		}
		return "", errors.New("unexpected role " + d.Role)
	}
}

func TestEngineMergeConflictQuestion(t *testing.T) {
	var briefs []string
	var mu sync.Mutex
	var eng *Engine
	e, _, _, repo := setup(t, conflictDelegate(&briefs, &mu, func() *Engine { return eng }))
	eng = e
	s, err := e.Submit(repo, mustParse(t, `name: cf
defaults: {executor: headless, checks: []}
stages:
- {id: A, prompt: a, commit: {message: "feat: a", files: [shared.txt]}}
- {id: B, prompt: b, commit: {message: "feat: b"}}
- {id: C, prompt: c, depends_on: [A, B]}
`), "", true)
	if err != nil {
		t.Fatal(err)
	}
	waitFor(t, "question", func() bool {
		e.mu.Lock()
		defer e.mu.Unlock()
		return s.Stages["C"].Question != ""
	})
	if err := e.Answer(s.ID, "A", "x"); err == nil {
		t.Fatal("A has no question")
	}
	if st, _ := e.Status(s.ID); !strings.Contains(st, "¿a antes que b?") {
		t.Fatal(st)
	}
	if err := e.Answer(s.ID, "C", "sí, a primero"); err != nil {
		t.Fatal(err)
	}
	waitFor(t, "C done", func() bool {
		e.mu.Lock()
		defer e.mu.Unlock()
		return s.Stages["C"].Status == Done
	})
	mu.Lock()
	runs := len(briefs)
	mu.Unlock()
	if runs != 1 {
		t.Fatalf("the answer must reach the same resolver run, got %d runs", runs)
	}
	if s.Stages["C"].Question != "" {
		t.Fatal("question must be cleared once answered")
	}
	out, _ := git(repo, "show", BranchName(s.ID, "C")+":shared.txt")
	if out != "a\nb" {
		t.Fatalf("resolved content %q", out)
	}
	// bc made A's and B's commits with the planned messages.
	for id, want := range map[string]string{"A": "feat: a", "B": "feat: b"} {
		if msg, _ := git(repo, "log", "-1", "--format=%s", BranchName(s.ID, id)); msg != want {
			t.Fatalf("%s commit %q", id, msg)
		}
	}
	// C had no commit spec: the agent committed it.
	if msg, _ := git(repo, "log", "-1", "--format=%s", BranchName(s.ID, "C")); msg != "agent commit" {
		t.Fatalf("C commit %q", msg)
	}
}

func TestEngineCommitLeftoversGoToAgent(t *testing.T) {
	var prompts []string
	var mu sync.Mutex
	del := func(ctx context.Context, d workflow.Delegation) (string, error) {
		switch d.Role {
		case "implement":
			os.WriteFile(filepath.Join(d.Dir, "listed.txt"), []byte("1"), 0o644)
			return "ok\nBC_READY", os.WriteFile(filepath.Join(d.Dir, "extra.txt"), []byte("2"), 0o644)
		case "commit":
			mu.Lock()
			prompts = append(prompts, d.Brief)
			mu.Unlock()
			_, err := CommitAll(d.Dir, "agent: extra")
			return "ok", err
		}
		return "", errors.New("unexpected role " + d.Role)
	}
	e, _, _, repo := setup(t, del)
	s, err := e.Submit(repo, mustParse(t, `name: lo
defaults: {executor: headless, checks: []}
stages:
- {id: A, prompt: a, commit: {message: "feat: listed", files: [listed.txt, missing.txt]}}
`), "", true)
	if err != nil {
		t.Fatal(err)
	}
	waitFor(t, "done", func() bool {
		e.mu.Lock()
		defer e.mu.Unlock()
		return s.Stages["A"].Status == Done
	})
	log, _ := git(repo, "log", "--format=%s", BranchName(s.ID, "A"))
	if !strings.HasPrefix(log, "agent: extra\nfeat: listed") {
		t.Fatal(log)
	}
	mu.Lock()
	defer mu.Unlock()
	if len(prompts) != 1 || !strings.Contains(prompts[0], "feat: listed") {
		t.Fatal(prompts)
	}
}

func TestEngineSessionStagePlannedCommit(t *testing.T) {
	e, h, _, repo := setup(t, fakeDelegate)
	s, err := e.Submit(repo, mustParse(t, `name: sc
stages:
- {id: A, prompt: implementá A, checks: [], commit: {message: "feat(a): add a"}}
`), "", true)
	if err != nil {
		t.Fatal(err)
	}
	var id, dir string
	waitFor(t, "session", func() bool { id, dir = h.session("/A"); return id != "" })
	h.Publish(events.Event{SessionID: id, Name: "SessionStart", Payload: json.RawMessage(`{"source":"startup"}`)})
	waitFor(t, "prompt", func() bool { return len(h.Sent(id)) == 1 })
	os.WriteFile(filepath.Join(dir, "a.go"), []byte("package a"), 0o644)
	h.Publish(events.Event{SessionID: id, Name: "Stop", Payload: json.RawMessage(`{"last_assistant_message":"BC_READY"}`)})
	waitFor(t, "done", func() bool {
		e.mu.Lock()
		defer e.mu.Unlock()
		return s.Stages["A"].Status == Done
	})
	if n := len(h.Sent(id)); n != 1 {
		t.Fatal("bc commits itself: no commit prompt expected", h.Sent(id))
	}
	if msg, _ := git(repo, "log", "-1", "--format=%s", BranchName(s.ID, "A")); msg != "feat(a): add a" {
		t.Fatal(msg)
	}
}

func TestEngineResubmitReplacesUnstarted(t *testing.T) {
	e, _, _, repo := setup(t, nil)
	if _, err := e.Submit(repo, mustParse(t, "name: d\ntitle: Draft\nstages:\n- {id: A, prompt: a}\n"), "", false); err != nil {
		t.Fatal(err)
	}
	s, err := e.Submit(repo, mustParse(t, "name: d\ntitle: Draft v2\ndescription: two stages\nstages:\n- {id: A, prompt: a}\n- {id: B, prompt: b}\n"), "", false)
	if err != nil {
		t.Fatal(err)
	}
	if s.ID != "d" || len(e.plans) != 1 || len(s.Stages) != 2 || s.Plan.Title != "Draft v2" {
		t.Fatalf("id=%s plans=%d stages=%d title=%q", s.ID, len(e.plans), len(s.Stages), s.Plan.Title)
	}
	b, err := os.ReadFile(filepath.Join(filepath.Dir(s.path), "plan.yml"))
	if err != nil || !strings.Contains(string(b), "Draft v2") {
		t.Fatalf("plan.yml not rewritten: %v %s", err, b)
	}
}

func TestEngineEditAndDelete(t *testing.T) {
	e, _, _, repo := setup(t, nil)
	s, err := e.Submit(repo, mustParse(t, "name: ed\nstages:\n- {id: A, prompt: a}\n- {id: B, prompt: b, depends_on: [A]}\n"), "", false)
	if err != nil {
		t.Fatal(err)
	}
	headless, opencode, high := ExecHeadless, "opencode", "high"
	if err := e.EditStage(s.ID, "B", StageEdit{Executor: &headless, Backend: &opencode, Effort: &high}, nil); err != nil {
		t.Fatal(err)
	}
	got, _ := e.Get(s.ID)
	st, _ := got.Plan.Stage("B")
	if st.Executor != ExecHeadless || st.Backend != "opencode" || st.Effort != "high" {
		t.Fatalf("%+v", st.Opts)
	}
	np := "new prompt"
	if err := e.EditStage(s.ID, "B", StageEdit{Prompt: &np}, nil); err != nil {
		t.Fatal(err)
	}
	got, _ = e.Get(s.ID)
	if st, _ := got.Plan.Stage("B"); st.Prompt != np || st.Executor != ExecHeadless {
		t.Fatalf("prompt edit: %+v", st)
	}
	empty := " "
	if err := e.EditStage(s.ID, "B", StageEdit{Prompt: &empty}, nil); err == nil {
		t.Fatal("an empty prompt must fail")
	}
	bad := "bogus"
	if err := e.EditStage(s.ID, "B", StageEdit{Executor: &bad}, nil); err == nil {
		t.Fatal("invalid edit must fail")
	}
	if st, _ := got.Plan.Stage("B"); st.Executor != ExecHeadless {
		t.Fatal("a failed edit must not change the plan")
	}
	got.Stages["A"].Status = Done
	if err := e.EditStage(s.ID, "A", StageEdit{Effort: &high}, nil); err == nil {
		t.Fatal("only pending stages can be edited")
	}
	ask := workflow.OnDoneAsk
	if err := e.EditStage(s.ID, "", StageEdit{OnDone: &ask}, nil); err != nil {
		t.Fatal(err)
	}
	got, _ = e.Get(s.ID)
	if st, _ := got.Plan.Stage("B"); got.Plan.Resolve(st).OnDone != workflow.OnDoneAsk {
		t.Fatal("plan default on_done must reach pending stages")
	}
	four, zero := 4, 0
	if err := e.EditStage(s.ID, "B", StageEdit{MaxParallel: &four}, nil); err == nil {
		t.Fatal("max_parallel on a stage must fail")
	}
	if err := e.EditStage(s.ID, "", StageEdit{MaxParallel: &zero}, nil); err == nil {
		t.Fatal("max_parallel 0 must fail")
	}
	if err := e.EditStage(s.ID, "", StageEdit{MaxParallel: &four}, nil); err != nil {
		t.Fatal(err)
	}
	if got, _ = e.Get(s.ID); got.Plan.Parallel() != 4 {
		t.Fatal("max_parallel not applied:", got.Plan.Parallel())
	}
	dir := filepath.Dir(got.path)
	if err := e.Delete(s.ID); err != nil {
		t.Fatal(err)
	}
	if _, err := e.Get(s.ID); err == nil {
		t.Fatal("deleted plan still listed")
	}
	if _, err := os.Stat(dir); !os.IsNotExist(err) {
		t.Fatal("state dir must be removed")
	}
}

func TestEngineRaiseMaxParallelStartsWaiting(t *testing.T) {
	release := make(chan struct{})
	var active int32
	del := func(ctx context.Context, d workflow.Delegation) (string, error) {
		if d.Role != "implement" {
			return fakeDelegate(ctx, d)
		}
		atomic.AddInt32(&active, 1)
		select {
		case <-release:
		case <-ctx.Done():
		}
		name := strings.Fields(d.Brief)[0]
		return "hecho\nBC_READY", os.WriteFile(filepath.Join(d.Dir, name+".txt"), []byte(name), 0o644)
	}
	e, _, _, repo := setup(t, del)
	s, err := e.Submit(repo, mustParse(t, `name: mp
max_parallel: 1
defaults: {executor: headless, checks: []}
stages:
- {id: A, prompt: a}
- {id: B, prompt: b}
- {id: C, prompt: c}
`), "", true)
	if err != nil {
		t.Fatal(err)
	}
	waitFor(t, "one stage running", func() bool { return atomic.LoadInt32(&active) == 1 })
	three := 3
	if err := e.EditStage(s.ID, "", StageEdit{MaxParallel: &three}, nil); err != nil {
		t.Fatal(err)
	}
	waitFor(t, "every stage running", func() bool { return atomic.LoadInt32(&active) == 3 })
	close(release)
	waitFor(t, "plan complete", func() bool {
		e.mu.Lock()
		defer e.mu.Unlock()
		return s.Complete()
	})
}

func TestEngineFinishSteps(t *testing.T) {
	e, h, _, repo := setup(t, fakeDelegate)
	s, err := e.Submit(repo, mustParse(t, `name: fin
finish: [commit, merge, tests, pr]
merge: {pr_base: main}
defaults: {executor: headless, checks: []}
stages:
- {id: A, prompt: a}
- {id: B, prompt: b, depends_on: [A]}
`), "main1", true)
	if err != nil {
		t.Fatal(err)
	}
	waitFor(t, "handoff", func() bool { return len(h.Sent("main1")) == 1 })
	m := h.Sent("main1")[0]
	for _, want := range []string{"git switch -c plan/fin", "- bc/fin/A\n- bc/fin/B", "Paso tests", "Paso push", "gh pr create", "contra main", "bc plan step fin"} {
		if !strings.Contains(m, want) {
			t.Fatalf("prompt lacks %q:\n%s", want, m)
		}
	}
	if strings.Contains(m, "Paso clean") {
		t.Fatal("clean is not a step of this plan")
	}
	e.mu.Lock()
	if c := s.Stages["B"].Commits; len(c) != 1 || !strings.HasSuffix(c[0], "agent commit") {
		t.Fatalf("B commits (its own only): %q", c)
	}
	if st := s.Step(FinishMerge); s.Handoff != "main1" || st == nil || st.Status != StepSent || s.Step(StepHandoff).Status != StepDone {
		t.Fatalf("finish: %+v", s.Final)
	}
	e.mu.Unlock()

	// Reported done before merging: git says no.
	if err := e.Step(s.ID, FinishMerge, StepDone, ""); err == nil {
		t.Fatal("merge done accepted without the branches in")
	}
	e.mu.Lock()
	st := s.Step(FinishMerge)
	if st.Status != StepFailed || st.Merged["bc/fin/A"] || !strings.Contains(st.Note, "bc/fin/B") {
		t.Fatalf("%+v", st)
	}
	e.mu.Unlock()

	// The main session merges into plan/fin and ends its turn: bc sees it.
	for _, args := range [][]string{{"switch", "-q", "-c", "plan/fin"}, {"merge", "-q", "--no-ff", "--no-edit", "bc/fin/B"}} {
		if _, err := git(repo, args...); err != nil {
			t.Fatal(err)
		}
	}
	h.Publish(events.Event{SessionID: "main1", Name: "Stop"})
	waitFor(t, "merge verified", func() bool {
		e.mu.Lock()
		defer e.mu.Unlock()
		return s.Step(FinishMerge).Status == StepDone
	})
	for _, n := range []string{FinishTests, FinishPush} {
		if err := e.Step(s.ID, n, StepDone, ""); err != nil {
			t.Fatal(err)
		}
	}
	if err := e.Step(s.ID, FinishPR, StepDone, "https://example.com/pr/1"); err != nil {
		t.Fatal(err)
	}
	e.mu.Lock()
	defer e.mu.Unlock()
	if !s.Finished() || s.Step(FinishPR).Note != "https://example.com/pr/1" {
		t.Fatalf("%+v", s.Final)
	}
}

func TestEngineNoCommit(t *testing.T) {
	e, h, _, repo := setup(t, fakeDelegate)
	s, err := e.Submit(repo, mustParse(t, `name: nc
finish: [tests]
defaults: {executor: headless, checks: []}
stages:
- {id: A, prompt: a}
`), "main1", true)
	if err != nil {
		t.Fatal(err)
	}
	waitFor(t, "handoff", func() bool { return len(h.Sent("main1")) == 1 })
	if m := h.Sent("main1")[0]; !strings.Contains(m, "sin commitear") || strings.Contains(m, "git merge") {
		t.Fatal(m)
	}
	e.mu.Lock()
	defer e.mu.Unlock()
	if len(s.Stages["A"].Commits) != 0 || !Dirty(e.worktree(s, "A")) {
		t.Fatal("stage must not commit", s.Stages["A"].Commits)
	}
}

func TestEngineHeadlessRetryUsesUnconfirmedWork(t *testing.T) {
	var calls atomic.Int32
	del := func(ctx context.Context, d workflow.Delegation) (string, error) {
		if d.Role != "implement" {
			return "", fmt.Errorf("unexpected role %s", d.Role)
		}
		file := filepath.Join(d.Dir, "partial")
		if calls.Add(1) == 1 {
			return "progress update", os.WriteFile(file, []byte("draft"), 0o644)
		}
		b, err := os.ReadFile(file)
		if err != nil || string(b) != "draft" || !strings.Contains(d.Brief, "Pedido original:\nwrite draft") {
			return "", fmt.Errorf("recovery context missing: file %q, %v, brief %q", b, err, d.Brief)
		}
		return "completed\nBC_READY", nil
	}
	e, _, _, repo := setup(t, del)
	s, err := e.Submit(repo, mustParse(t, `name: retry-context
finish: []
defaults: {executor: headless, checks: [], on_done: ask}
stages:
- {id: A, prompt: write draft}
`), "", true)
	if err != nil {
		t.Fatal(err)
	}
	waitFor(t, "interrupted stage", func() bool {
		e.mu.Lock()
		defer e.mu.Unlock()
		return s.Stages["A"].Status == Interrupted
	})
	if err := e.Approve(s.ID, "A"); err == nil {
		t.Fatal("unconfirmed work was offered for approval")
	}
	if err := e.Retry(s.ID, "A"); err != nil {
		t.Fatal(err)
	}
	waitFor(t, "approval after retry", func() bool {
		e.mu.Lock()
		defer e.mu.Unlock()
		return s.Stages["A"].Phase == string(workflow.AwaitingApproval)
	})
	if err := e.Approve(s.ID, "A"); err != nil {
		t.Fatal(err)
	}
	waitFor(t, "retry completion", func() bool {
		e.mu.Lock()
		defer e.mu.Unlock()
		return s.Complete()
	})
}

func TestEngineRetryAfterRestartRechecksConfirmedWork(t *testing.T) {
	var checked atomic.Bool
	e, h, wf, repo := setup(t, func(_ context.Context, d workflow.Delegation) (string, error) {
		if d.Role != "review" || !strings.Contains(d.Brief, "confirmed summary") || strings.Contains(d.Brief, "BC_READY") {
			return "", fmt.Errorf("wrong recovery brief: %s %s", d.Role, d.Brief)
		}
		checked.Store(true)
		return "SIN HALLAZGOS", nil
	})
	s, err := e.Submit(repo, mustParse(t, `name: restart
finish: []
defaults: {executor: headless, checks: [review], on_done: ask}
stages:
- {id: A, prompt: original task}
`), "", false)
	if err != nil {
		t.Fatal(err)
	}
	e.mu.Lock()
	s.Begin("A")
	s.Stages["A"].Progress = &workflow.Progress{State: workflow.AwaitingApproval, Summary: "confirmed summary"}
	err = s.Save()
	e.mu.Unlock()
	if err != nil {
		t.Fatal(err)
	}
	next := NewEngine(h, wf, e.delegate, e.store, e.log)
	if err := next.Load(); err != nil {
		t.Fatal(err)
	}
	if err := next.Retry(s.ID, "A"); err != nil {
		t.Fatal(err)
	}
	waitFor(t, "fresh review and approval", func() bool {
		next.mu.Lock()
		defer next.mu.Unlock()
		return next.plans[s.ID].Stages["A"].Phase == string(workflow.AwaitingApproval)
	})
	if !checked.Load() {
		t.Fatal("the resumed stage did not run review")
	}
	if err := next.Approve(s.ID, "A"); err != nil {
		t.Fatal(err)
	}
	waitFor(t, "resumed stage completion", func() bool {
		next.mu.Lock()
		defer next.mu.Unlock()
		return next.plans[s.ID].Complete()
	})
}

func TestEngineSessionRetryResumesClaude(t *testing.T) {
	e, h, wf, repo := setup(t, nil)
	s, err := e.Submit(repo, mustParse(t, `name: resume-session
finish: []
defaults: {checks: []}
stages:
- {id: A, prompt: original task}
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
	h.Publish(events.Event{SessionID: "s1", Name: "SessionStart", Payload: json.RawMessage(`{"session_id":"first-conversation"}`)})
	waitFor(t, "initial prompt", func() bool { return len(h.Sent("s1")) == 1 })
	status := current()
	if err := os.WriteFile(filepath.Join(status.Worktree, "draft.txt"), []byte("my changes"), 0o644); err != nil {
		t.Fatal(err)
	}
	if err := h.Kill("s1"); err != nil {
		t.Fatal(err)
	}
	waitFor(t, "interrupted session", func() bool { return current().Status == Interrupted })
	if err := e.Retry(s.ID, "A"); err != nil {
		t.Fatal(err)
	}
	waitFor(t, "resumed session", func() bool { return current().Session == "s2" && wf.State("s2") != "" })
	h.Publish(events.Event{SessionID: "s2", Name: "SessionStart"})
	waitFor(t, "continuation prompt", func() bool { return len(h.Sent("s2")) == 1 })
	log, err := os.ReadFile(LogPath(s, "A"))
	if err != nil || !strings.Contains(string(log), "claude --resume first-conversation") {
		t.Fatalf("did not attempt to resume first conversation: %s, %v", log, err)
	}
	if text := h.Sent("s2")[0]; !strings.Contains(text, "Retomá esta etapa") || !strings.Contains(text, "original task") {
		t.Fatalf("missing recovery context: %q", text)
	}
	if b, err := os.ReadFile(filepath.Join(status.Worktree, "draft.txt")); err != nil || string(b) != "my changes" {
		t.Fatalf("retry lost worktree changes: %q, %v", b, err)
	}
	h.Publish(events.Event{SessionID: "s2", Name: "Stop", Payload: json.RawMessage(`{"last_assistant_message":"BC_READY"}`)})
	waitFor(t, "resumed session completion", func() bool { return current().Status == Done })
}

func TestEngineRetryResumesCommit(t *testing.T) {
	var implements, reviews, commits atomic.Int32
	delegate := func(ctx context.Context, d workflow.Delegation) (string, error) {
		switch d.Role {
		case "implement":
			implements.Add(1)
		case "review":
			reviews.Add(1)
		case "commit":
			commits.Add(1)
		}
		return fakeDelegate(ctx, d)
	}
	for _, planned := range []bool{true, false} {
		t.Run(fmt.Sprintf("planned=%t", planned), func(t *testing.T) {
			implements.Store(0)
			reviews.Store(0)
			commits.Store(0)
			e, _, _, repo := setup(t, delegate)
			hooks := t.TempDir()
			hook := filepath.Join(hooks, "pre-commit")
			if err := os.WriteFile(hook, []byte("#!/bin/sh\nexit 1\n"), 0o755); err != nil {
				t.Fatal(err)
			}
			if _, err := git(repo, "config", "core.hooksPath", hooks); err != nil {
				t.Fatal(err)
			}
			definition := `name: retry-commit
defaults: {executor: headless, checks: [review], on_done: ask}
stages:
- id: A
  prompt: a
`
			if planned {
				definition += "  commit: {message: 'feat: add a'}\n"
			}
			s, err := e.Submit(repo, mustParse(t, definition), "", true)
			if err != nil {
				t.Fatal(err)
			}
			stage := func() StageState {
				e.mu.Lock()
				defer e.mu.Unlock()
				return *s.Stages["A"]
			}
			waitFor(t, "approval", func() bool { return stage().Phase == "awaiting_approval" })
			if err := e.Approve(s.ID, "A"); err != nil {
				t.Fatal(err)
			}
			waitFor(t, "commit failure", func() bool { return stage().Status == Failed })
			if err := os.Remove(hook); err != nil {
				t.Fatal(err)
			}
			if err := e.Retry(s.ID, "A"); err != nil {
				t.Fatal(err)
			}
			waitFor(t, "commit retry completes without approval", func() bool { return stage().Status == Done })
			if implements.Load() != 1 || reviews.Load() != 1 || commits.Load() > 1 {
				t.Fatalf("retry repeated work: implement=%d review=%d commit agent=%d",
					implements.Load(), reviews.Load(), commits.Load())
			}
			if Dirty(stage().Worktree) {
				t.Fatal("retry left uncommitted changes")
			}
		})
	}
}

// A handoff that can't be delivered says why, and another session can take it.
func TestEngineHandoffFailureReason(t *testing.T) {
	for name, tc := range map[string]struct{ main, want string }{
		"no session":     {"", "fuera de una sesión"},
		"session exited": {"gone1", "session gone1 has exited"},
	} {
		t.Run(name, func(t *testing.T) {
			e, h, _, repo := setup(t, fakeDelegate)
			h.gone = "gone1"
			e.HandoffModel = func() string { return HandoffOff }
			s, err := e.Submit(repo, mustParse(t, `name: ho
finish: [commit, merge]
defaults: {executor: headless, checks: []}
stages:
- {id: A, prompt: a}
`), tc.main, true)
			if err != nil {
				t.Fatal(err)
			}
			step := func() FinishStep {
				e.mu.Lock()
				defer e.mu.Unlock()
				if st := s.Step(StepHandoff); st != nil {
					return *st
				}
				return FinishStep{}
			}
			waitFor(t, "handoff failed", func() bool { return step().Status == StepFailed })
			if n := step().Note; !strings.Contains(n, tc.want) {
				t.Fatalf("note %q lacks %q", n, tc.want)
			}
			if err := e.Handoff(s.ID, "other"); err != nil {
				t.Fatal(err)
			}
			if st := step(); st.Status != StepDone || st.Note != "" || len(h.Sent("other")) != 1 {
				t.Fatalf("after resend: %+v, sent %d", st, len(h.Sent("other")))
			}
		})
	}
}

// Revising a plan from outside a session keeps the main session it had.
func TestEngineResubmitKeepsMainSession(t *testing.T) {
	e, _, _, repo := setup(t, fakeDelegate)
	src := "name: keep\nstages:\n- {id: A, prompt: a}\n"
	for _, tc := range []struct{ send, want string }{{"main1", "main1"}, {"", "main1"}, {"main2", "main2"}} {
		s, err := e.Submit(repo, mustParse(t, src), tc.send, false)
		if err != nil {
			t.Fatal(err)
		}
		if s.MainSession != tc.want {
			t.Fatalf("submit from %q: main session %q, want %q", tc.send, s.MainSession, tc.want)
		}
	}
}

// Without a live main session bc opens a light one for the finish steps, and
// closes it once they are done.
func TestEngineHandoffOpensSession(t *testing.T) {
	src := `name: %s
finish: [commit, tests]
defaults: {executor: headless, checks: []}
stages:
- {id: A, prompt: a}
`
	view := func(e *Engine, s *State) State {
		e.mu.Lock()
		defer e.mu.Unlock()
		return s.Copy()
	}
	start := func(t *testing.T, e *Engine, repo, name, main string) *State {
		t.Helper()
		s, err := e.Submit(repo, mustParse(t, fmt.Sprintf(src, name)), main, true)
		if err != nil {
			t.Fatal(err)
		}
		waitFor(t, "handoff of "+name, func() bool { return view(e, s).Handoff != "" })
		return s
	}
	exited := func(h *fakeHost, id string) bool {
		h.mu.Lock()
		defer h.mu.Unlock()
		select {
		case <-h.done[id]:
			return true
		default:
			return false
		}
	}
	for name, main := range map[string]string{"no main session": "", "main session exited": "gone1"} {
		t.Run(name, func(t *testing.T) {
			e, h, _, repo := setup(t, fakeDelegate)
			h.gone = "gone1"
			s := start(t, e, repo, "auto", main)
			v := view(e, s)
			id := v.Handoff
			h.mu.Lock()
			o, dir := h.opts[id], h.sessions[id]
			h.mu.Unlock()
			if !v.HandoffAuto || dir != s.Project || o.Model != "sonnet" || o.PermissionMode != "auto" || !strings.Contains(o.Prompt, "Paso tests") || !strings.Contains(o.Prompt, "bc ask") {
				t.Fatalf("auto %v, dir %q, opts %+v", v.HandoffAuto, dir, o)
			}
			// A turn that ends with steps left (a question, say) keeps it open.
			h.Publish(events.Event{SessionID: id, Name: "Stop"})
			time.Sleep(50 * time.Millisecond)
			if exited(h, id) {
				t.Fatal("closed with steps left")
			}
			if err := e.Step(s.ID, FinishTests, StepDone, ""); err != nil {
				t.Fatal(err)
			}
			h.Publish(events.Event{SessionID: id, Name: "Stop"})
			waitFor(t, "session closed", func() bool { return exited(h, id) })
			time.Sleep(50 * time.Millisecond)
			if v := view(e, s); !v.Finished() {
				t.Fatalf("finish: %+v", v.Final)
			}
		})
	}
	t.Run("exits early, then resend", func(t *testing.T) {
		e, h, _, repo := setup(t, fakeDelegate)
		e.HandoffModel = func() string { return "haiku" }
		s := start(t, e, repo, "early", "")
		id := view(e, s).Handoff
		h.mu.Lock()
		h.gone = id
		h.mu.Unlock()
		_ = h.Kill(id)
		waitFor(t, "failure reported", func() bool { return view(e, s).Final[0].Status == StepFailed })
		if v := view(e, s); !strings.Contains(v.Final[0].Note, id) || v.Final[1].Status != StepPending {
			t.Fatalf("finish: %+v", v.Final)
		}
		if err := e.Handoff(s.ID, ""); err != nil {
			t.Fatal(err)
		}
		v := view(e, s)
		h.mu.Lock()
		defer h.mu.Unlock()
		if v.Handoff == id || v.Final[0].Status != StepDone || h.opts[v.Handoff].Model != "haiku" {
			t.Fatalf("resend: %+v", v)
		}
	})
	t.Run("plans of a project share it", func(t *testing.T) {
		e, h, _, repo := setup(t, fakeDelegate)
		a := start(t, e, repo, "one", "")
		b := start(t, e, repo, "two", "")
		id := view(e, a).Handoff
		if got := view(e, b).Handoff; got != id || len(h.Sent(id)) != 1 {
			t.Fatalf("sessions %s and %s, sent %d", id, got, len(h.Sent(id)))
		}
		_ = e.Step(a.ID, FinishTests, StepDone, "")
		h.Publish(events.Event{SessionID: id, Name: "Stop"})
		time.Sleep(50 * time.Millisecond)
		if exited(h, id) {
			t.Fatal("closed with the other plan's steps left")
		}
	})
	t.Run("a live main session wins", func(t *testing.T) {
		e, _, _, repo := setup(t, fakeDelegate)
		s := start(t, e, repo, "main", "main1")
		if v := view(e, s); v.Handoff != "main1" || v.HandoffAuto {
			t.Fatalf("handoff %q auto %v", v.Handoff, v.HandoffAuto)
		}
	})
}

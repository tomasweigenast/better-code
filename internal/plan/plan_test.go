package plan

import (
	"errors"
	"os"
	"path/filepath"
	"strings"
	"testing"

	"github.com/tomasweigenast/better-code/internal/prompts"
)

const sample = `
name: m9
max_parallel: 2
defaults: { executor: headless, backend: opencode, checks: [review] }
check_agents: { review: { backend: claude, model: sonnet } }
stages:
  - id: M9.1
    title: base
    prompt_file: m91.md
    executor: session
    model: opus
  - id: M9.2
    prompt: hacé dos
    depends_on: [M9.1]
  - id: M9.3
    prompt: hacé tres
    depends_on: [M9.1]
    checks: []
  - id: gate
    kind: checkpoint
    depends_on: [M9.2, M9.3]
    checks: [review, tests]
merge: { order: [M9.1, M9.3] }
`

func TestLoadAndResolve(t *testing.T) {
	dir := t.TempDir()
	os.WriteFile(filepath.Join(dir, "plan.yml"), []byte(sample), 0o644)
	os.WriteFile(filepath.Join(dir, "m91.md"), []byte("prompt de base"), 0o644)
	p, err := Load(filepath.Join(dir, "plan.yml"))
	if err != nil {
		t.Fatal(err)
	}
	s1, _ := p.Stage("M9.1")
	if s1.Prompt != "prompt de base" || s1.Executor != ExecSession || s1.Backend != "claude" || s1.Model != "opus" {
		t.Fatalf("%+v", s1)
	}
	s2, _ := p.Stage("M9.2")
	if s2.Executor != ExecHeadless || s2.Backend != "opencode" || strings.Join(*s2.Checks, ",") != "review" || s2.OnDone != "auto" || *s2.MaxRounds != 2 {
		t.Fatalf("defaults not applied: %+v", s2)
	}
	p.Defaults.Model = "sonnet"
	if s2, _ := p.Stage("M9.2"); s2.Model != "sonnet" {
		t.Fatal("same backend as defaults inherits the model:", s2.Model)
	}
	if s1, _ := p.Stage("M9.1"); s1.Model != "opus" {
		t.Fatal(s1.Model)
	}
	p.Defaults.Backend = "" // claude
	if s2, _ := p.Stage("M9.2"); s2.Model != "sonnet" || s2.Backend != "claude" {
		t.Fatal(s2)
	}
	p.Stages[2].Backend = "cmd"
	if s3, _ := p.Stage("M9.3"); s3.Model != "" {
		t.Fatal("a claude default model must not leak to another backend:", s3.Model)
	}
	p.Stages[2].Backend = ""
	p.Defaults.Backend = "opencode"
	if s3, _ := p.Stage("M9.3"); len(*s3.Checks) != 0 {
		t.Fatal("explicit empty checks must stay empty")
	}
	waves, _ := p.Waves()
	if len(waves) != 3 || strings.Join(waves[1], ",") != "M9.2,M9.3" {
		t.Fatal(waves)
	}
	if got := strings.Join(p.MergeOrder(), ","); got != "M9.1,M9.3,M9.2,gate" {
		t.Fatal(got)
	}
	if tb := p.Table(); !strings.Contains(tb, "Wave 2: M9.2 ║ M9.3") || !strings.Contains(tb, "checkpoint") {
		t.Fatal(tb)
	}
}

func TestValidate(t *testing.T) {
	bad := map[string]string{
		"cycle":       "name: x\nstages:\n- {id: a, prompt: p, depends_on: [b]}\n- {id: b, prompt: p, depends_on: [a]}\n",
		"unknown dep": "name: x\nstages:\n- {id: a, prompt: p, depends_on: [z]}\n",
		"dup":         "name: x\nstages:\n- {id: a, prompt: p}\n- {id: a, prompt: p}\n",
		"no prompt":   "name: x\nstages:\n- {id: a}\n",
		"bad id":      "name: x\nstages:\n- {id: 'a b', prompt: p}\n",
		"bad name":    "name: ../x\nstages:\n- {id: a, prompt: p}\n",
		"executor":    "name: x\nstages:\n- {id: a, prompt: p, executor: robot}\n",
		"check":       "name: x\nstages:\n- {id: a, prompt: p, checks: [lint]}\n",
		"session+oc":  "name: x\nstages:\n- {id: a, prompt: p, backend: opencode}\n",
		"ckpt nodeps": "name: x\nstages:\n- {id: a, kind: checkpoint}\n",
		"merge":       "name: x\nstages:\n- {id: a, prompt: p}\nmerge: {order: [z]}\n",
		"unknown key": "name: x\nstagez: []\n",
		"no stages":   "name: x\n",
		"commit msg":  "name: x\nstages:\n- {id: a, prompt: p, commit: {files: [a.go]}}\n",
		"commit abs":  "name: x\nstages:\n- {id: a, prompt: p, commit: {message: m, files: [/etc/x]}}\n",
		"commit up":   "name: x\nstages:\n- {id: a, prompt: p, commit: {message: m, files: [../x]}}\n",
		"finish step": "name: x\nfinish: [deploy]\nstages:\n- {id: a, prompt: p}\n",
		"finish dup":  "name: x\nfinish: [merge, merge, commit]\nstages:\n- {id: a, prompt: p}\n",
		"merge nocom": "name: x\nfinish: [merge]\nstages:\n- {id: a, prompt: p}\n",
		"pr nomerge":  "name: x\nfinish: [commit, pr]\nstages:\n- {id: a, prompt: p}\n",
		"push nomrg":  "name: x\nfinish: [commit, push]\nstages:\n- {id: a, prompt: p}\n",
		"deps nocom":  "name: x\nfinish: [tests]\nstages:\n- {id: a, prompt: p}\n- {id: b, prompt: p, depends_on: [a]}\n",
		"bad branch":  "name: x\nfinish: [commit, merge, pr]\nmerge: {branch: 'a b'}\nstages:\n- {id: a, prompt: p}\n",
		"tests_by":    "name: x\nstages:\n- {id: a, prompt: p, tests_by: foo}\n",
	}
	for name, y := range bad {
		p, err := Parse([]byte(y))
		if err == nil {
			err = p.Validate()
		}
		if err == nil {
			t.Errorf("%s: expected error", name)
		}
	}
}

func newTestState(t *testing.T, y string) *State {
	t.Helper()
	p, err := Parse([]byte(y))
	if err != nil {
		t.Fatal(err)
	}
	if err := p.Validate(); err != nil {
		t.Fatal(err)
	}
	s := NewState("x", "/p", "base", p)
	s.Started = true
	return s
}

func TestScheduler(t *testing.T) {
	s := newTestState(t, `name: x
max_parallel: 2
stages:
- {id: a, prompt: p}
- {id: b, prompt: p, depends_on: [a]}
- {id: c, prompt: p, depends_on: [a]}
- {id: d, prompt: p, depends_on: [a]}
- {id: e, prompt: p, depends_on: [b]}
`)
	if r := s.Ready(); strings.Join(r, ",") != "a" {
		t.Fatal(r)
	}
	s.Begin("a")
	if len(s.Ready()) != 0 {
		t.Fatal("deps not done")
	}
	s.Finish("a", nil)
	if r := s.Ready(); strings.Join(r, ",") != "b,c" {
		t.Fatal("max_parallel must cap:", r)
	}
	s.Begin("b")
	s.Begin("c")
	s.Finish("b", errors.New("boom"))
	if s.Stages["e"].Status != Blocked || s.Stages["b"].Status != Failed {
		t.Fatal("failure must block dependents")
	}
	if r := s.Ready(); strings.Join(r, ",") != "d" {
		t.Fatal("independent stages continue:", r)
	}
	if err := s.Retry("b"); err != nil || s.Stages["e"].Status != Pending {
		t.Fatal("retry must unblock", err)
	}
	if s.Retry("a") == nil {
		t.Fatal("done stage cannot be retried")
	}
	s.Begin("b")
	s.Interrupt()
	if s.Stages["b"].Status != Interrupted || s.Stages["c"].Status != Interrupted || s.Stages["e"].Status != Blocked {
		t.Fatal("interrupt", s.Summary())
	}
	if s.Complete() {
		t.Fatal("not complete")
	}
	s.Started = false
	if len(s.Ready()) != 0 {
		t.Fatal("stopped plan schedules nothing")
	}
}

func TestStatePersistence(t *testing.T) {
	s := newTestState(t, "name: x\nstages:\n- {id: a, prompt: p}\n")
	s.path = filepath.Join(t.TempDir(), "state.json")
	s.Begin("a")
	if err := s.Save(); err != nil {
		t.Fatal(err)
	}
	got, err := LoadState(s.path)
	if err != nil || got.Stages["a"].Status != Running || got.Plan.Stages[0].Prompt != "p" || got.Dir() != filepath.Dir(s.path) {
		t.Fatal(got, err)
	}
}

func TestStepsResolve(t *testing.T) {
	src := `name: p
check_agents:
  review: {model: opus}
defaults:
  steps:
    - [review, {name: docs, prompt: revisá la doc}]
    - tests
stages:
  - id: a
    prompt: x
  - id: b
    prompt: y
    checks: [tests]
  - id: c
    prompt: z
    steps: []
`
	p, err := Parse([]byte(src))
	if err != nil {
		t.Fatal(err)
	}
	if err := p.Validate(); err != nil {
		t.Fatal(err)
	}
	a, _ := p.Stage("a")
	if g := *a.Steps; len(g) != 2 || len(g[0]) != 2 || g[0][0].Model != "opus" || g[0][1].Role != "custom" {
		t.Fatalf("%+v", g)
	}
	if strings.Join(*a.Checks, ",") != "review,docs,tests" {
		t.Fatalf("%v", *a.Checks)
	}
	b, _ := p.Stage("b")
	if g := *b.Steps; len(g) != 1 || g[0][0].Role != "tests" {
		t.Fatalf("%+v", g)
	}
	c, _ := p.Stage("c")
	if len(*c.Steps) != 0 {
		t.Fatalf("%+v", *c.Steps)
	}
}

func TestResolveCompact(t *testing.T) {
	p, err := Parse([]byte(`name: c
defaults:
  compact: {threshold: 70}
stages:
  - id: a
    prompt: x
  - id: b
    prompt: y
    compact: {after_steps: true}
`))
	if err != nil {
		t.Fatal(err)
	}
	a, _ := p.Stage("a")
	b, _ := p.Stage("b")
	if a.Compact == nil || a.Compact.Threshold != 70 || a.Compact.AfterSteps {
		t.Fatalf("a: %+v", a.Compact)
	}
	if b.Compact == nil || !b.Compact.AfterSteps {
		t.Fatalf("b: %+v", b.Compact)
	}
	p.Defaults.Compact.Threshold = 120
	if err := p.Validate(); err == nil {
		t.Fatal("threshold 120 accepted")
	}
}

func TestFinishSteps(t *testing.T) {
	for y, want := range map[string]string{
		"":                                "commit,merge,tests,clean",
		"finish: []\n":                    "",
		"finish: [pr, commit, merge]\n":   "commit,merge,push,pr",
		"finish: [clean, tests]\n":        "tests,clean",
		"finish: [commit, merge, push]\n": "commit,merge,push",
	} {
		p := mustParse(t, "name: x\n"+y+"stages:\n- {id: a, prompt: p}\n")
		if err := p.Validate(); err != nil {
			t.Fatal(y, err)
		}
		if got := strings.Join(p.FinishSteps(), ","); got != want {
			t.Errorf("%q: got %s, want %s", y, got, want)
		}
	}
}

func TestFinishState(t *testing.T) {
	s := newTestState(t, "name: x\nfinish: [commit, merge, pr]\nstages:\n- {id: a, prompt: p}\n")
	if err := s.SetFinish("merge", StepDone, ""); err == nil {
		t.Fatal("no finish steps yet")
	}
	s.Stages["a"].Status = Done
	s.InitFinish()
	var names []string
	for _, f := range s.Final {
		names = append(names, f.Name)
	}
	if strings.Join(names, ",") != "handoff,merge,push,pr" {
		t.Fatal(names)
	}
	if err := s.SetFinish("tests", StepDone, ""); err == nil {
		t.Fatal("tests is not a step of this plan")
	}
	if err := s.SetFinish("merge", "great", ""); err == nil {
		t.Fatal("bad status accepted")
	}
	for _, n := range names {
		if s.Finished() {
			t.Fatal("finished too early")
		}
		if err := s.SetFinish(n, StepDone, "n"); err != nil {
			t.Fatal(err)
		}
	}
	if !s.Finished() {
		t.Fatal("every step done")
	}
	c := s.Copy()
	c.Final[0].Status = StepFailed
	if s.Final[0].Status != StepDone {
		t.Fatal("copy shares finish steps")
	}
}

func TestAcpPolicyStepOverridesPlan(t *testing.T) {
	p := mustParse(t, `name: acp
check_agents:
  tests: {backend: cmd-acp, model: deepseek, acp_policy: manual}
stages:
  - {id: A, prompt: a, checks: [tests]}
  - id: B
    prompt: b
    steps: [{role: tests, acp_policy: strict}]
  - id: C
    prompt: c
    steps: [{role: tests, backend: cmd-acp, effort: high}]
`)
	for i, want := range []string{"manual", "strict", "manual"} {
		step := (*p.Resolve(p.Stages[i]).Steps)[0][0]
		if step.Backend != "cmd-acp" || step.ACPPolicy != want {
			t.Fatalf("stage %s resolved to %+v", p.Stages[i].ID, step)
		}
	}
	explicit := (*p.Resolve(p.Stages[2]).Steps)[0][0]
	if explicit.Model != "" || explicit.Effort != "high" {
		t.Fatalf("explicit agent config changed: %+v", explicit)
	}
}

func TestTestsBy(t *testing.T) {
	p, err := Parse([]byte(`name: t
stages:
  - {id: a, prompt: x, checks: [review, tests]}
  - {id: b, prompt: y, checks: [tests], tests_by: implementer}
  - {id: c, prompt: z, checks: [review]}
`))
	if err != nil {
		t.Fatal(err)
	}
	a, _ := p.Stage("a")
	b, _ := p.Stage("b")
	c, _ := p.Stage("c")
	if a.TestsBy != TestsByCheck || b.TestsBy != TestsByImplementer {
		t.Fatalf("tests_by a=%q b=%q", a.TestsBy, b.TestsBy)
	}
	check := prompts.Render("plan.tests_by_check", nil)
	impl := prompts.Render("plan.tests_by_implementer", nil)
	if pa := stagePrompt(a); !strings.Contains(pa, check) || strings.Contains(pa, impl) {
		t.Fatalf("stage a prompt:\n%s", pa)
	}
	if pb := stagePrompt(b); !strings.Contains(pb, impl) || strings.Contains(pb, check) {
		t.Fatalf("stage b prompt:\n%s", pb)
	}
	if pc := stagePrompt(c); strings.Contains(pc, check) || strings.Contains(pc, impl) {
		t.Fatalf("stage c (no tests step) prompt:\n%s", pc)
	}
	p.Defaults.TestsBy = TestsByImplementer
	if a, _ := p.Stage("a"); a.TestsBy != TestsByImplementer {
		t.Fatalf("defaults tests_by not applied: %q", a.TestsBy)
	}
}

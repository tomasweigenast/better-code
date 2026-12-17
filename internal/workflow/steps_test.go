package workflow

import (
	"strings"
	"testing"

	"gopkg.in/yaml.v3"
)

func TestGroupYAMLShorthand(t *testing.T) {
	var gs []Group
	src := "- review\n- [tests, {name: perf, prompt: mirá el rendimiento}]\n"
	if err := yaml.Unmarshal([]byte(src), &gs); err != nil {
		t.Fatal(err)
	}
	gs = Normalize(gs)
	if len(gs) != 2 || len(gs[0]) != 1 || gs[0][0].Role != StepReview || len(gs[1]) != 2 {
		t.Fatalf("%+v", gs)
	}
	if p := gs[1][1]; p.Role != StepCustom || p.Name != "perf" {
		t.Fatalf("%+v", p)
	}
	if err := ValidateGroups(gs); err != nil {
		t.Fatal(err)
	}
	bad := []Group{{{Name: "x", Role: StepCustom}}}
	if ValidateGroups(bad) == nil {
		t.Fatal("custom step without prompt accepted")
	}
	dup := []Group{{{Name: "review", Role: StepReview}}, {{Name: "review", Role: StepReview}}}
	if ValidateGroups(dup) == nil {
		t.Fatal("duplicate names accepted")
	}
}

// A parallel group is judged once every step answered; findings of all its
// steps go back in one fix round.
func TestMachineParallelGroup(t *testing.T) {
	cfg := Default()
	cfg.OnDone = OnDoneAuto
	cfg.AfterApproval = nil
	cfg.Steps = []Group{
		{{Name: "review", Role: StepReview}, {Name: "perf", Role: StepCustom, Prompt: "check perf"}},
		{{Name: "tests", Role: StepTests}},
	}
	m := NewMachine(cfg)
	m.Begin("do it")
	acts := m.Stop("done")
	var dels []Action
	for _, a := range acts {
		if a.Kind == Delegate {
			dels = append(dels, a)
		}
	}
	if len(dels) != 2 || dels[1].Step.Role != StepCustom || !strings.Contains(dels[1].Text, "check perf") {
		t.Fatalf("%+v", acts)
	}
	if got := m.Result("perf", "RISK: slow loop", nil); got != nil {
		t.Fatalf("judged before the group finished: %+v", got)
	}
	acts = m.Result("review", "INFO: fine", nil)
	if m.State != Fixing || len(acts) != 2 || acts[1].Kind != Inject || !strings.Contains(acts[1].Text, "slow loop") {
		t.Fatalf("state %s %+v", m.State, acts)
	}
	// After the fix the pipeline restarts from the first group.
	acts = m.Stop("fixed")
	m.Result("review", "ok", nil)
	acts = m.Result("perf", "ok", nil)
	if len(acts) != 2 || acts[1].Kind != Delegate || acts[1].Role != "tests" {
		t.Fatalf("%+v", acts)
	}
	acts = m.Result("tests", "RESULTADO: OK", nil)
	if m.State != Idle || acts[len(acts)-1].Kind != Done {
		t.Fatalf("state %s %+v", m.State, acts)
	}
}

// The tests brief says who owns the tests (plan tests_by).
func TestTestsBrief(t *testing.T) {
	for testsBy, want := range map[string]string{
		"check":       "Sos el dueño de los tests",
		"implementer": "El implementador ya escribió tests",
		"":            "no los dupliques: completá los huecos",
	} {
		cfg := Default()
		cfg.TestsBy = testsBy
		m := NewMachine(cfg)
		b := m.brief(Step{Name: "tests", Role: StepTests})
		if !strings.Contains(b, want) {
			t.Fatalf("tests_by %q: brief misses %q:\n%s", testsBy, want, b)
		}
	}
}

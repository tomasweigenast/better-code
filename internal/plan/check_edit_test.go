package plan

import (
	"testing"

	"github.com/tomasweigenast/better-code/internal/workflow"
)

func TestCheckAgentEdit(t *testing.T) {
	groups := []workflow.Group{{
		{Role: "review", Name: "security", AgentSpec: workflow.AgentSpec{Backend: "claude", Model: "opus", Effort: "high"}},
		{Role: "tests", AgentSpec: workflow.AgentSpec{Model: "haiku"}},
	}}
	p := &Plan{Stages: []Stage{
		{ID: "implicit"},
		{ID: "explicit", Opts: Opts{Steps: &groups}},
		{ID: "running", Opts: Opts{Steps: &groups}},
	}}
	s := NewState("plan", "", "", p)
	s.Stages["running"].Status = Running
	model := "sonnet"

	if err := applyCheckEdits(p, s, map[string]CheckAgentEdit{"review": {Model: &model}}); err != nil {
		t.Fatal(err)
	}
	if got := (*p.Resolve(p.Stages[0]).Steps)[0][0].Model; got != model {
		t.Fatalf("inherited model = %q", got)
	}
	if got := (*p.Resolve(p.Stages[1]).Steps)[0][0].Model; got != "opus" {
		t.Fatalf("explicit model = %q", got)
	}
	if err := applyCheckEdits(p, s, map[string]CheckAgentEdit{"review": {Model: &model, All: true}}); err != nil {
		t.Fatal(err)
	}
	pipeline := *p.Resolve(p.Stages[1]).Steps
	want := workflow.AgentSpec{Backend: "claude", Model: model, Effort: "high"}
	if len(pipeline) != 1 || len(pipeline[0]) != 2 || pipeline[0][0].AgentSpec != want ||
		pipeline[0][0].Name != "security" || pipeline[0][1].Model != "haiku" {
		t.Fatalf("unexpected explicit pipeline: %+v", pipeline)
	}
	if got := (*p.Resolve(p.Stages[2]).Steps)[0][0].Model; got != "opus" {
		t.Fatalf("running stage model = %q", got)
	}
	if p.Stages[0].Steps != nil {
		t.Fatal("implicit stage stopped inheriting its pipeline")
	}
}

func TestCheckAgentEditRequiresCommonBackend(t *testing.T) {
	groups := []workflow.Group{{{Role: "review", AgentSpec: workflow.AgentSpec{Backend: "opencode"}}}}
	p := &Plan{Stages: []Stage{{ID: "explicit", Opts: Opts{Steps: &groups}}}}
	s := NewState("plan", "", "", p)
	model := "sonnet"
	if err := applyCheckEdits(p, s, map[string]CheckAgentEdit{"review": {Model: &model, All: true}}); err == nil {
		t.Fatal("accepted a model-only edit for mixed backends")
	}
	backend := "claude"
	if err := applyCheckEdits(p, s, map[string]CheckAgentEdit{"review": {Backend: &backend, Model: &model, All: true}}); err != nil {
		t.Fatal(err)
	}
	if got := (*p.Resolve(p.Stages[0]).Steps)[0][0].AgentSpec; got.Backend != backend || got.Model != model {
		t.Fatalf("agent = %+v", got)
	}
}

func TestClearAllACPOverridesKeepsInheritedBackend(t *testing.T) {
	groups := []workflow.Group{{{Role: "tests", AgentSpec: workflow.AgentSpec{ACPPolicy: "strict"}}}}
	p := &Plan{
		CheckAgents: map[string]workflow.AgentSpec{
			"tests": {Backend: "cmd-acp", ACPPolicy: "manual"},
		},
		Stages: []Stage{{ID: "A", Opts: Opts{Steps: &groups}}},
	}
	s := NewState("plan", "", "", p)
	clear := ""
	if err := applyCheckEdits(p, s, map[string]CheckAgentEdit{"tests": {ACPPolicy: &clear, All: true}}); err != nil {
		t.Fatal(err)
	}
	got := (*p.Resolve(p.Stages[0]).Steps)[0][0].AgentSpec
	if got.Backend != "cmd-acp" || got.ACPPolicy != "" {
		t.Fatalf("agent = %+v", got)
	}
}

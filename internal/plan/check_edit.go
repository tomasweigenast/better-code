package plan

import (
	"fmt"
	"strings"

	"github.com/tomasweigenast/better-code/internal/workflow"
)

// CheckAgentEdit updates a role default and optionally patches explicit agents.
type CheckAgentEdit struct {
	ACPPolicy *string `json:"acp_policy,omitempty"`
	Backend   *string `json:"backend,omitempty"`
	Model     *string `json:"model,omitempty"`
	Effort    *string `json:"effort,omitempty"`
	All       bool    `json:"all,omitempty"`
}

func (ed CheckAgentEdit) apply(a workflow.AgentSpec) workflow.AgentSpec {
	if ed.Backend != nil {
		a.Backend = strings.TrimSpace(*ed.Backend)
	}
	if ed.Model != nil {
		a.Model = strings.TrimSpace(*ed.Model)
	}
	if ed.Effort != nil {
		a.Effort = strings.TrimSpace(*ed.Effort)
	}
	if ed.ACPPolicy != nil {
		a.ACPPolicy = strings.TrimSpace(*ed.ACPPolicy)
	}
	return a
}

func applyCheckEdits(p *Plan, s *State, edits map[string]CheckAgentEdit) error {
	for role, ed := range edits {
		if role != workflow.StepReview && role != workflow.StepTests {
			return fmt.Errorf("unknown check role %q", role)
		}
		if p.CheckAgents == nil {
			p.CheckAgents = make(map[string]workflow.AgentSpec)
		}
		def := ed.apply(p.CheckAgents[role])
		if def == (workflow.AgentSpec{}) {
			delete(p.CheckAgents, role)
		} else {
			p.CheckAgents[role] = def
		}
		if !ed.All {
			continue
		}
		for i := range p.Stages {
			st := &p.Stages[i]
			if s.Stages[st.ID].Status != Pending {
				continue
			}
			groups := p.StepGroups(*st)
			changed := false
			for gi := range groups {
				for si := range groups[gi] {
					step := &groups[gi][si]
					if step.Role != role || step.AgentSpec == (workflow.AgentSpec{}) {
						continue
					}
					if step.AgentSpec.HasAgentOverride() && ed.Backend == nil &&
						(def.Model != "" && ed.Model != nil || def.Effort != "" && ed.Effort != nil) &&
						firstNonEmpty(step.Backend, "claude") != firstNonEmpty(def.Backend, "claude") {
						return fmt.Errorf("%s: choose a common backend to update %s across different backends", st.ID, role)
					}
					next := ed.apply(step.AgentSpec)
					if step.AgentSpec.HasAgentOverride() && !next.HasAgentOverride() && def.HasAgentOverride() {
						// Keep the explicit agent on its implicit Claude backend.
						next.Backend = "claude"
					}
					if next != step.AgentSpec {
						step.AgentSpec = next
						changed = true
					}
				}
			}
			if changed {
				st.Steps, st.Checks = &groups, nil
			}
		}
	}
	return nil
}

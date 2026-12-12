package workflow

import (
	"fmt"
	"regexp"

	"gopkg.in/yaml.v3"

	"github.com/tomasweigenast/better-code/internal/agent"
)

// Step roles. Presets brief the agent with a built-in prompt; custom steps
// carry their own.
const (
	StepReview = "review"
	StepTests  = "tests"
	StepCustom = "custom"
)

// Step is one agent that runs after a turn (review, tests or a custom one).
type Step struct {
	Name      string `yaml:"name,omitempty" json:"name"` // unique in the pipeline; presets default to the role
	Role      string `yaml:"role,omitempty" json:"role"` // review | tests | custom
	Prompt    string `yaml:"prompt,omitempty" json:"prompt,omitempty"`
	Edits     bool   `yaml:"edits,omitempty" json:"edits,omitempty"` // custom: may edit files
	AgentSpec `yaml:",inline"`
}

// Group is a set of steps that run in parallel; groups run in series.
type Group []Step

// UnmarshalYAML accepts "review" as shorthand for {role: review}.
func (s *Step) UnmarshalYAML(n *yaml.Node) error {
	if n.Kind == yaml.ScalarNode {
		*s = Step{Role: n.Value}
		s.normalize()
		return nil
	}
	type plain Step
	var p plain
	if err := n.Decode(&p); err != nil {
		return err
	}
	*s = Step(p)
	s.normalize()
	return nil
}

// UnmarshalYAML accepts a single step as a group of one.
func (g *Group) UnmarshalYAML(n *yaml.Node) error {
	if n.Kind != yaml.SequenceNode {
		var s Step
		if err := n.Decode(&s); err != nil {
			return err
		}
		*g = Group{s}
		return nil
	}
	var steps []Step
	if err := n.Decode(&steps); err != nil {
		return err
	}
	*g = steps
	return nil
}

func (s *Step) normalize() {
	if s.Role == "" {
		if s.Prompt != "" {
			s.Role = StepCustom
		} else {
			s.Role = s.Name
		}
	}
	if s.Name == "" && s.Role != StepCustom {
		s.Name = s.Role
	}
}

// Normalize fills names and roles of every step.
func Normalize(gs []Group) []Group {
	out := make([]Group, 0, len(gs))
	for _, g := range gs {
		ng := make(Group, 0, len(g))
		for _, s := range g {
			s.normalize()
			ng = append(ng, s)
		}
		if len(ng) > 0 {
			out = append(out, ng)
		}
	}
	return out
}

// GroupsFrom turns a flat list of preset roles (review, tests) into one step
// per group, in series.
func GroupsFrom(roles []string, specs map[string]AgentSpec) []Group {
	gs := make([]Group, 0, len(roles))
	for _, r := range roles {
		gs = append(gs, Group{{Name: r, Role: r, AgentSpec: specs[r]}})
	}
	return gs
}

var stepNameRe = regexp.MustCompile(`^[A-Za-z0-9][A-Za-z0-9 ._-]{0,39}$`)

func (s AgentSpec) ValidateACP(role string) error {
	if !agent.ValidACPPolicy(s.ACPPolicy) || (s.ACPPolicy != "" && role != StepTests) {
		return fmt.Errorf("acp_policy %q: use auto, manual or strict on a tests step", s.ACPPolicy)
	}
	return nil
}

// ValidateGroups checks roles, names and custom prompts.
func ValidateGroups(gs []Group) error {
	seen := map[string]bool{}
	for _, g := range gs {
		if len(g) == 0 {
			return fmt.Errorf("steps: empty group")
		}
		for _, s := range g {
			if err := s.AgentSpec.ValidateACP(s.Role); err != nil {
				return fmt.Errorf("step %q: %w", s.Name, err)
			}
			switch s.Role {
			case StepReview, StepTests:
			case StepCustom:
				if s.Prompt == "" {
					return fmt.Errorf("step %q: a custom step needs a prompt", s.Name)
				}
			default:
				return fmt.Errorf("step %q: unknown role %q (review, tests, custom)", s.Name, s.Role)
			}
			if !stepNameRe.MatchString(s.Name) {
				return fmt.Errorf("step name %q: 1-40 letters, digits, spaces, '.', '_' or '-'", s.Name)
			}
			if seen[s.Name] {
				return fmt.Errorf("duplicate step name %q", s.Name)
			}
			seen[s.Name] = true
		}
	}
	return nil
}

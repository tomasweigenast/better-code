// Package workflow automates the per-project loop: prompt queue, review,
// tests, approval, commit, /clear and the next prompt.
package workflow

import (
	"bytes"
	"errors"
	"fmt"
	"io"
	"strings"

	"gopkg.in/yaml.v3"

	"github.com/tomasweigenast/better-code/internal/prompts"
)

const (
	OnDoneAuto = "auto"
	OnDoneAsk  = "ask"
)

type Limits struct {
	// MaxReviewRounds is how many times findings are sent back to Claude for a
	// fix before the result is handed to the user.
	MaxReviewRounds int `yaml:"max_review_rounds"`
}

// AgentSpec picks the backend, model and effort of a delegated agent. Empty
// fields use the role's defaults (claude backend).
type AgentSpec struct {
	ACPPolicy string `yaml:"acp_policy,omitempty" json:"acp_policy,omitempty"`
	Backend   string `yaml:"backend,omitempty" json:"backend,omitempty"`
	Model     string `yaml:"model,omitempty" json:"model,omitempty"`
	Effort    string `yaml:"effort,omitempty" json:"effort,omitempty"`
}

// HasAgentOverride reports whether the backend or model selection is explicit.
func (s AgentSpec) HasAgentOverride() bool {
	return s.Backend != "" || s.Model != "" || s.Effort != ""
}

// ReadGuard configures the PreToolUse hook that blocks unbounded reads of big files.
type ReadGuard struct {
	Enabled  bool `yaml:"enabled" json:"enabled"`
	MinLines int  `yaml:"min_lines" json:"min_lines"`
}

// Compact configures compacting a session's context while its checks run
// (the session is idle then, and the checks read the repo, not the session).
type Compact struct {
	AfterSteps bool `yaml:"after_steps" json:"after_steps"` // always, when the checks start
	Threshold  int  `yaml:"threshold" json:"threshold"`     // or when context used >= this % (0 = off)
}

// Config is a project's workflow configuration, stored by Store outside the repo.
type Config struct {
	Pipeline      []string             `yaml:"pipeline"`       // review, tests
	OnDone        string               `yaml:"on_done"`        // auto | ask
	AfterApproval []string             `yaml:"after_approval"` // commit, clear, next
	Hold          []string             `yaml:"hold"`           // never done automatically
	Limits        Limits               `yaml:"limits"`
	CommitPrompt  string               `yaml:"commit_prompt,omitempty"` // overrides the default commit prompt
	Checks        map[string]AgentSpec `yaml:"checks,omitempty"`        // per pipeline role: review, tests
	// Steps, when set, replaces Pipeline: groups run in series, the steps of
	// a group in parallel.
	Steps     []Group   `yaml:"steps,omitempty"`
	ReadGuard ReadGuard `yaml:"read_guard"`
	Compact   Compact   `yaml:"compact"`
	// TestsBy is who writes the tests (plan stages): check | implementer;
	// empty in a session workflow.
	TestsBy string `yaml:"tests_by,omitempty"`
}

// Default returns the configuration used when a field is not set.
func Default() Config {
	return Config{
		Pipeline:      []string{"review", "tests"},
		OnDone:        OnDoneAsk,
		AfterApproval: []string{"commit", "clear", "next"},
		Hold:          []string{"push", "tag", "merge"},
		Limits:        Limits{MaxReviewRounds: 2},
		ReadGuard:     ReadGuard{Enabled: true, MinLines: 350},
		Compact:       Compact{Threshold: 50},
	}
}

// Parse decodes and validates a config, filling defaults.
func Parse(b []byte) (Config, error) {
	cfg := Default()
	// Decode over the defaults: keys present in the file replace them, absent
	// keys keep them.
	dec := yaml.NewDecoder(bytes.NewReader(b))
	dec.KnownFields(true)
	if err := dec.Decode(&cfg); err != nil && !errors.Is(err, io.EOF) {
		return cfg, fmt.Errorf("config: %w", err)
	}
	return cfg, cfg.Validate()
}

// Validate checks the config values.
func (c Config) Validate() error {
	for _, s := range c.Pipeline {
		if s != "review" && s != "tests" {
			return fmt.Errorf("pipeline: unknown stage %q (review, tests)", s)
		}
	}
	for _, s := range c.AfterApproval {
		if s != "commit" && s != "clear" && s != "next" {
			return fmt.Errorf("after_approval: unknown step %q (commit, clear, next)", s)
		}
	}
	if c.OnDone != OnDoneAuto && c.OnDone != OnDoneAsk {
		return fmt.Errorf("on_done: %q (auto, ask)", c.OnDone)
	}
	for role, spec := range c.Checks {
		if err := spec.ValidateACP(role); err != nil {
			return err
		}
		if role != "review" && role != "tests" {
			return fmt.Errorf("checks: unknown role %q (review, tests)", role)
		}
	}
	if err := ValidateGroups(Normalize(c.Steps)); err != nil {
		return err
	}
	if c.Compact.Threshold < 0 || c.Compact.Threshold > 100 {
		return fmt.Errorf("compact.threshold must be between 0 and 100")
	}
	if c.ReadGuard.MinLines < 0 {
		return fmt.Errorf("read_guard.min_lines must be >= 0")
	}
	if c.Limits.MaxReviewRounds < 0 {
		return fmt.Errorf("limits.max_review_rounds must be >= 0")
	}
	return nil
}

// Groups returns the steps that run after each turn.
func (c Config) Groups() []Group {
	if len(c.Steps) > 0 {
		return Normalize(c.Steps)
	}
	return GroupsFrom(c.Pipeline, c.Checks)
}

// Commit returns the prompt that makes Claude commit, honoring Hold.
func (c Config) Commit() string {
	if c.CommitPrompt != "" {
		return c.CommitPrompt
	}
	return prompts.Render("workflow.commit", map[string]any{"Hold": strings.Join(c.Hold, ", ")})
}

// Package workflow automates the per-project loop: prompt queue, review,
// tests, approval, commit, /clear and the next prompt.
package workflow

import (
	"bytes"
	"errors"
	"fmt"
	"io"
	"os"
	"path/filepath"
	"strings"

	"gopkg.in/yaml.v3"
)

// ConfigFile is the per-project configuration file name.
const ConfigFile = ".better-code.yml"

const (
	OnDoneAuto = "auto"
	OnDoneAsk  = "ask"
)

type Limits struct {
	// MaxReviewRounds is how many times findings are sent back to Claude for a
	// fix before the result is handed to the user.
	MaxReviewRounds int `yaml:"max_review_rounds"`
}

// Config is the content of .better-code.yml.
type Config struct {
	Pipeline      []string `yaml:"pipeline"`       // review, tests
	OnDone        string   `yaml:"on_done"`        // auto | ask
	AfterApproval []string `yaml:"after_approval"` // commit, clear, next
	Hold          []string `yaml:"hold"`           // never done automatically
	Limits        Limits   `yaml:"limits"`
	Queue         string   `yaml:"queue"`         // queue dir, relative to the project
	CommitPrompt  string   `yaml:"commit_prompt"` // overrides the default commit prompt
}

// Default returns the configuration used when a field is not set.
func Default() Config {
	return Config{
		Pipeline:      []string{"review", "tests"},
		OnDone:        OnDoneAsk,
		AfterApproval: []string{"commit", "clear", "next"},
		Hold:          []string{"push", "tag", "merge"},
		Limits:        Limits{MaxReviewRounds: 2},
		Queue:         filepath.Join(".better-code", "queue"),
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
		return cfg, fmt.Errorf("%s: %w", ConfigFile, err)
	}
	return cfg, cfg.validate()
}

// Load reads <dir>/.better-code.yml. A missing file yields the defaults.
func Load(dir string) (Config, error) {
	b, err := os.ReadFile(filepath.Join(dir, ConfigFile))
	if os.IsNotExist(err) {
		return Default(), nil
	}
	if err != nil {
		return Default(), err
	}
	return Parse(b)
}

func (c Config) validate() error {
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
	if c.Limits.MaxReviewRounds < 0 {
		return fmt.Errorf("limits.max_review_rounds must be >= 0")
	}
	if c.Queue == "" {
		return fmt.Errorf("queue must not be empty")
	}
	return nil
}

// QueueDir resolves the queue directory for a project.
func (c Config) QueueDir(projectDir string) string {
	if filepath.IsAbs(c.Queue) {
		return c.Queue
	}
	return filepath.Join(projectDir, c.Queue)
}

// Commit returns the prompt that makes Claude commit, honoring Hold.
func (c Config) Commit() string {
	if c.CommitPrompt != "" {
		return c.CommitPrompt
	}
	p := "Commiteá los cambios localmente con un mensaje Conventional Commits. " +
		"No agregues atribución de IA ni Co-Authored-By."
	if len(c.Hold) > 0 {
		p += " No hagas " + strings.Join(c.Hold, ", ") + "."
	}
	return p
}

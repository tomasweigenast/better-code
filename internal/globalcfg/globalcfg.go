// Package globalcfg is bc's machine-wide configuration
// (~/.better-code/config.yml), chosen with `bc setup` on first use.
package globalcfg

import (
	"bytes"
	"errors"
	"fmt"
	"io"
	"net"
	"os"
	"path/filepath"
	"strconv"
	"time"

	"gopkg.in/yaml.v3"

	"github.com/tomasweigenast/better-code/internal/ipc"
)

// Dashboard configures the local web dashboard served by the daemon.
type Dashboard struct {
	Enabled bool   `yaml:"enabled" json:"enabled"`
	Port    int    `yaml:"port" json:"port"`
	Bind    string `yaml:"bind" json:"bind"`
}

// Addr is the listen address.
func (d Dashboard) Addr() string { return net.JoinHostPort(d.Bind, strconv.Itoa(d.Port)) }

// URL is the address to open in a browser.
func (d Dashboard) URL() string {
	host := d.Bind
	if host == "" || host == "0.0.0.0" || host == "::" || host == "127.0.0.1" {
		host = "localhost"
	}
	return "http://" + net.JoinHostPort(host, strconv.Itoa(d.Port)) + "/"
}

// Config is the global configuration.
type Config struct {
	Dashboard Dashboard `yaml:"dashboard" json:"dashboard"`
	// Editor opens a stage's worktree from the dashboard ("Open in..."): a
	// command that takes a directory, e.g. "code", "cursor", "zed",
	// "idea". Empty: VS Code if installed, else the system default.
	Editor string `yaml:"editor,omitempty" json:"editor"`
	// StuckMinutes: a working session with no hook events and no output for
	// this long is reported stuck (0: default 10, negative: never).
	StuckMinutes int `yaml:"stuck_minutes,omitempty" json:"stuck_minutes"`
	// AgentIdleMinutes: a headless agent (plan stage, check) that writes
	// nothing for this long is stopped as hung (0: default 15, negative:
	// never; backends.yml idle_timeout overrides it per backend).
	AgentIdleMinutes int `yaml:"agent_idle_minutes,omitempty" json:"agent_idle_minutes"`
	// OnAgentStall is what bc does when a headless agent hangs or hits a
	// usage limit: ask (default: pause and ask which agent takes over),
	// fallback (the backend's fallback chain takes over) or fail.
	OnAgentStall string `yaml:"on_agent_stall,omitempty" json:"on_agent_stall"`
	// HandoffModel runs a finished plan's last steps (merge, tests...) when
	// its main session is gone: bc opens a session with it (default sonnet;
	// "none": report it and wait for the user).
	HandoffModel string `yaml:"handoff_model,omitempty" json:"handoff_model,omitempty"`
	// Telemetry: bc-launched claude sessions export OpenTelemetry to the
	// daemon (authoritative cost/tokens, tool decisions, API errors).
	// On by default.
	Telemetry bool `yaml:"telemetry" json:"telemetry"`
	// Memory is the per-project memory (`bc memory enable`). Nil until the
	// user changes it, so an older daemon never sees the key by default.
	Memory *Memory `yaml:"memory,omitempty" json:"memory,omitempty"`
}

// Memory configures the per-project memory (internal/memory).
type Memory struct {
	// Enabled turns memory on: the engram binary is installed and supervised.
	Enabled bool `yaml:"enabled" json:"enabled"`
	// Extract lets a finished run propose memories (a memory-role agent).
	Extract bool `yaml:"extract" json:"extract"`
	// LLMRecall lets the memory role pick relevant memories when the text
	// search is weak.
	LLMRecall bool `yaml:"llm_recall" json:"llm_recall"`
	// Backend and Model run the memory role (default: claude, haiku).
	Backend string `yaml:"backend,omitempty" json:"backend,omitempty"`
	Model   string `yaml:"model,omitempty" json:"model,omitempty"`
}

// MemoryOn reports whether the project memory is enabled.
func (c Config) MemoryOn() bool { return c.Memory != nil && c.Memory.Enabled }

// MemorySettings is the memory section with its defaults (memory off until
// enabled; extraction and the LLM step on, with claude/haiku).
func (c Config) MemorySettings() Memory {
	if c.Memory == nil {
		return Memory{Extract: true, LLMRecall: true, Backend: "claude", Model: "haiku"}
	}
	m := *c.Memory
	if m.Backend == "" {
		m.Backend = "claude"
	}
	if m.Model == "" {
		m.Model = "haiku"
	}
	return m
}

// StuckAfter is StuckMinutes as a duration (0 when disabled).
func (c Config) StuckAfter() time.Duration {
	switch {
	case c.StuckMinutes < 0:
		return 0
	case c.StuckMinutes == 0:
		return 10 * time.Minute
	}
	return time.Duration(c.StuckMinutes) * time.Minute
}

// AgentIdle is AgentIdleMinutes as a duration (0 when disabled).
func (c Config) AgentIdle() time.Duration {
	switch {
	case c.AgentIdleMinutes < 0:
		return 0
	case c.AgentIdleMinutes == 0:
		return 15 * time.Minute
	}
	return time.Duration(c.AgentIdleMinutes) * time.Minute
}

// StallPolicy is OnAgentStall with its default (ask).
func (c Config) StallPolicy() string {
	switch c.OnAgentStall {
	case "fallback", "fail":
		return c.OnAgentStall
	}
	return "ask"
}

// DefaultPort is the dashboard's default port.
const DefaultPort = 7777

func Default() Config {
	return Config{Dashboard: Dashboard{Enabled: true, Port: DefaultPort, Bind: "127.0.0.1"}, Telemetry: true}
}

// Path is the config file.
func Path() string { return filepath.Join(ipc.Home(), "config.yml") }

// Exists reports whether the global config has been written.
func Exists() bool {
	_, err := os.Stat(Path())
	return err == nil
}

// Parse decodes and validates a config over the defaults.
func Parse(b []byte) (Config, error) {
	cfg := Default()
	dec := yaml.NewDecoder(bytes.NewReader(b))
	dec.KnownFields(true)
	if err := dec.Decode(&cfg); err != nil && !errors.Is(err, io.EOF) {
		return cfg, fmt.Errorf("config: %w", err)
	}
	return cfg, cfg.Validate()
}

// Load returns the stored config (defaults when missing), with
// $BC_DASHBOARD_PORT overriding the port.
func Load() (Config, error) {
	cfg := Default()
	b, err := os.ReadFile(Path())
	switch {
	case err == nil:
		if cfg, err = Parse(b); err != nil {
			return cfg, err
		}
	case !os.IsNotExist(err):
		return cfg, err
	}
	if v := os.Getenv("BC_DASHBOARD_PORT"); v != "" {
		p, err := strconv.Atoi(v)
		if err != nil {
			return cfg, fmt.Errorf("BC_DASHBOARD_PORT: %q is not a number", v)
		}
		cfg.Dashboard.Port = p
	}
	return cfg, cfg.Validate()
}

// Save validates and writes the config.
func Save(cfg Config) error {
	if err := cfg.Validate(); err != nil {
		return err
	}
	if err := os.MkdirAll(ipc.Home(), 0o700); err != nil {
		return err
	}
	b, err := yaml.Marshal(cfg)
	if err != nil {
		return err
	}
	return os.WriteFile(Path(), b, 0o600)
}

// Validate checks the values.
func (c Config) Validate() error {
	if c.Dashboard.Port < 1 || c.Dashboard.Port > 65535 {
		return fmt.Errorf("dashboard.port: %d out of range (1-65535)", c.Dashboard.Port)
	}
	if c.Dashboard.Bind == "" {
		return fmt.Errorf("dashboard.bind must not be empty")
	}
	switch c.OnAgentStall {
	case "", "ask", "fallback", "fail":
	default:
		return fmt.Errorf("on_agent_stall: %q (ask, fallback, fail)", c.OnAgentStall)
	}
	return nil
}

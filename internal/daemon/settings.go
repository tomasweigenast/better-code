package daemon

import (
	"bytes"
	"encoding/json"
	"errors"
	"fmt"
	"os"
	"os/exec"
	"path/filepath"
	"sort"
	"strings"

	"gopkg.in/yaml.v3"

	"github.com/tomasweigenast/better-code/internal/agent"
	"github.com/tomasweigenast/better-code/internal/dashboard"
	"github.com/tomasweigenast/better-code/internal/globalcfg"
	"github.com/tomasweigenast/better-code/internal/prompts"
	"github.com/tomasweigenast/better-code/internal/workflow"
)

// Settings used by the dashboard (dashboard.Settings). Everything is
// file-based: the daemon re-reads these files when it needs them, except the
// dashboard address and Telegram, which apply after a restart.

// GlobalSettings returns the stored global config.
func (d *Daemon) GlobalSettings() (globalcfg.Config, string, error) {
	cfg, err := globalcfg.Load()
	return cfg, globalcfg.Path(), err
}

// SaveGlobalSettings validates and stores the global config.
func (d *Daemon) SaveGlobalSettings(cfg globalcfg.Config) error { return globalcfg.Save(cfg) }

// PromptSettings lists every prompt with its effective template.
func (d *Daemon) PromptSettings() ([]dashboard.PromptSetting, string) {
	over := prompts.Overrides()
	var out []dashboard.PromptSetting
	for _, p := range prompts.List() {
		v, custom := over[p.Key]
		if !custom || strings.TrimSpace(v) == "" {
			v, custom = p.Default, false
		}
		out = append(out, dashboard.PromptSetting{Key: p.Key, Description: p.Description, Vars: p.Vars,
			Default: p.Default, Value: v, Custom: custom})
	}
	return out, prompts.Path()
}

// SavePrompt stores an override (validated against the prompt's fields).
func (d *Daemon) SavePrompt(key, text string) error { return prompts.Set(key, text) }

// ResetPrompt restores a prompt's default.
func (d *Daemon) ResetPrompt(key string) error { return prompts.Reset(key) }

// projectConfig is the dashboard view of a workflow config.
func projectConfig(cfg workflow.Config) dashboard.ProjectConfig {
	steps := cfg.Groups()
	if steps == nil {
		steps = []workflow.Group{}
	}
	nz := func(v []string) []string {
		if v == nil {
			return []string{}
		}
		return v
	}
	return dashboard.ProjectConfig{Steps: steps, OnDone: cfg.OnDone, AfterApproval: nz(cfg.AfterApproval),
		Hold: nz(cfg.Hold), MaxReviewRounds: cfg.Limits.MaxReviewRounds, CommitPrompt: cfg.CommitPrompt,
		ReadGuard: cfg.ReadGuard, Compact: &cfg.Compact}
}

// ProjectSettings returns the workflow config of every known project: the
// configured ones plus the roots of current sessions and plans.
func (d *Daemon) ProjectSettings() ([]dashboard.ProjectSettings, error) {
	roots, err := d.Store.Projects()
	if err != nil {
		return nil, err
	}
	seen := map[string]bool{}
	for _, r := range roots {
		seen[r] = true
	}
	for _, s := range d.Plans.Snapshot() {
		if !seen[s.Project] {
			seen[s.Project] = true
			roots = append(roots, s.Project)
		}
	}
	sort.Strings(roots)
	defaults := projectConfig(workflow.Default())
	out := make([]dashboard.ProjectSettings, 0, len(roots))
	for _, root := range roots {
		cfg, err := d.Store.Load(root)
		if err != nil {
			return nil, fmt.Errorf("%s: %w", root, err)
		}
		out = append(out, dashboard.ProjectSettings{Root: root, Name: filepath.Base(root),
			Path: d.Store.ConfigPath(root), Config: projectConfig(cfg), Defaults: defaults,
			Stored: d.Store.Exists(root)})
	}
	return out, nil
}

func checkRoot(root string) error {
	if !filepath.IsAbs(root) {
		return errors.New("project root must be an absolute path")
	}
	if fi, err := os.Stat(root); err != nil || !fi.IsDir() {
		return fmt.Errorf("project %s does not exist", root)
	}
	return nil
}

// SaveProjectSettings validates and stores a project's workflow config. Steps
// replace the legacy pipeline and checks; fields the dashboard does not edit
// are kept.
func (d *Daemon) SaveProjectSettings(root string, pc dashboard.ProjectConfig) error {
	if err := checkRoot(root); err != nil {
		return err
	}
	cfg, err := d.Store.Load(root)
	if err != nil {
		return err
	}
	cfg.Steps = workflow.Normalize(pc.Steps)
	cfg.Pipeline = []string{}
	cfg.Checks = nil
	cfg.OnDone = pc.OnDone
	cfg.AfterApproval = pc.AfterApproval
	cfg.Hold = pc.Hold
	cfg.Limits.MaxReviewRounds = pc.MaxReviewRounds
	cfg.CommitPrompt = strings.TrimSpace(pc.CommitPrompt)
	cfg.ReadGuard = pc.ReadGuard
	if pc.Compact != nil {
		cfg.Compact = *pc.Compact
	}
	if cfg.AfterApproval == nil {
		cfg.AfterApproval = []string{}
	}
	if cfg.Hold == nil {
		cfg.Hold = []string{}
	}
	return d.Store.Save(root, cfg)
}

// ResetProjectSettings deletes the project's config file.
func (d *Daemon) ResetProjectSettings(root string) error {
	if !filepath.IsAbs(root) {
		return errors.New("project root must be an absolute path")
	}
	if err := os.Remove(d.Store.ConfigPath(root)); err != nil && !os.IsNotExist(err) {
		return err
	}
	return nil
}

func (d *Daemon) backendsPath(scope string) string {
	if scope == "" {
		return filepath.Join(d.Store.Home, "backends.yml")
	}
	return filepath.Join(d.Store.ProjectDir(scope), "backends.yml")
}

// backendsOnly reads the backends of a single file (none when missing).
func backendsOnly(path string) (map[string]agent.ExecSpec, bool, error) {
	_, statErr := os.Stat(path)
	specs, err := agent.LoadFile(path)
	return specs, statErr == nil, err
}

func entries(specs map[string]agent.ExecSpec) []dashboard.BackendEntry {
	out := []dashboard.BackendEntry{}
	for name, s := range specs {
		_, err := exec.LookPath(s.Command)
		out = append(out, dashboard.BackendEntry{Name: name, Spec: s, Installed: err == nil})
	}
	sort.Slice(out, func(i, j int) bool { return out[i].Name < out[j].Name })
	return out
}

// BackendSettings returns the backends of a scope: "" is the global
// backends.yml, a project root its override file.
func (d *Daemon) BackendSettings(scope string) (dashboard.BackendsSettings, error) {
	if scope != "" && !filepath.IsAbs(scope) {
		return dashboard.BackendsSettings{}, errors.New("project root must be an absolute path")
	}
	p := d.backendsPath(scope)
	specs, exists, err := backendsOnly(p)
	if err != nil {
		return dashboard.BackendsSettings{}, err
	}
	out := dashboard.BackendsSettings{Scope: scope, Path: p, Exists: exists, Backends: entries(specs),
		Inherited: []dashboard.BackendEntry{}, Presets: entries(agent.Presets)}
	if scope != "" {
		global, _, err := backendsOnly(d.backendsPath(""))
		if err != nil {
			return out, err
		}
		out.Inherited = entries(global)
	}
	return out, nil
}

const backendsHeader = `# Backends for bc delegate / workflow checks / plan stages, managed by the
# bc dashboard (Settings > Backends). "claude" (claude -p) is built in.
# Placeholders in args: {model} {effort} {dir} {prompt}; an argument that
# expands to "" is dropped together with the flag before it.
`

// SaveBackendSettings validates and replaces the backends of a scope.
func (d *Daemon) SaveBackendSettings(scope string, specs map[string]agent.ExecSpec) error {
	if scope != "" {
		if err := checkRoot(scope); err != nil {
			return err
		}
	}
	for name, s := range specs {
		if err := agent.ValidName(name); err != nil {
			return err
		}
		if err := s.Validate(name); err != nil {
			return err
		}
	}
	if specs == nil {
		specs = map[string]agent.ExecSpec{}
	}
	var b bytes.Buffer
	b.WriteString(backendsHeader)
	enc := yaml.NewEncoder(&b)
	enc.SetIndent(2)
	if err := enc.Encode(map[string]any{"backends": specs}); err != nil {
		return err
	}
	p := d.backendsPath(scope)
	if err := os.MkdirAll(filepath.Dir(p), 0o700); err != nil {
		return err
	}
	tmp := p + ".tmp"
	if err := os.WriteFile(tmp, b.Bytes(), 0o600); err != nil {
		return err
	}
	// Validate as the daemon will load it: a project's fallbacks may name
	// global backends.
	files := []string{tmp}
	if scope != "" {
		files = []string{d.backendsPath(""), tmp}
	}
	if _, err := agent.LoadRegistry(files...); err != nil {
		_ = os.Remove(tmp)
		return errors.New(strings.ReplaceAll(err.Error(), tmp, "backends.yml"))
	}
	return os.Rename(tmp, p)
}

func (d *Daemon) telegramPath() string { return filepath.Join(d.Store.Home, "telegram.json") }

type telegramFile struct {
	Token string  `json:"token"`
	Users []int64 `json:"users"`
}

func (d *Daemon) readTelegram() (telegramFile, error) {
	var f telegramFile
	b, err := os.ReadFile(d.telegramPath())
	if os.IsNotExist(err) {
		return f, nil
	}
	if err != nil {
		return f, err
	}
	if err := json.Unmarshal(b, &f); err != nil {
		return f, fmt.Errorf("telegram.json: %w", err)
	}
	return f, nil
}

// TelegramSettings returns the allowed users and whether a token is set.
func (d *Daemon) TelegramSettings() (dashboard.TelegramSettings, error) {
	f, err := d.readTelegram()
	users := f.Users
	if users == nil {
		users = []int64{}
	}
	return dashboard.TelegramSettings{Path: d.telegramPath(), Users: users, TokenSet: f.Token != "",
		FromEnv: os.Getenv("BC_TELEGRAM_TOKEN") != ""}, err
}

// SaveTelegramSettings stores telegram.json; an empty token keeps the current one.
func (d *Daemon) SaveTelegramSettings(users []int64, token string) error {
	f, err := d.readTelegram()
	if err != nil {
		return err
	}
	if t := strings.TrimSpace(token); t != "" {
		if !strings.Contains(t, ":") {
			return errors.New("token looks wrong: a bot token is <id>:<secret> (from @BotFather)")
		}
		f.Token = t
	}
	for _, u := range users {
		if u <= 0 {
			return fmt.Errorf("user id %d must be a positive number", u)
		}
	}
	f.Users = users
	if f.Token != "" && len(f.Users) == 0 {
		return errors.New("add at least one allowed user id: without users nobody can use the bot")
	}
	b, err := json.MarshalIndent(f, "", "  ")
	if err != nil {
		return err
	}
	if err := os.MkdirAll(d.Store.Home, 0o700); err != nil {
		return err
	}
	return os.WriteFile(d.telegramPath(), b, 0o600)
}

package daemon

import (
	"bytes"
	"encoding/json"
	"errors"
	"fmt"
	"os"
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
	out := make([]dashboard.ProjectSettings, 0, len(roots))
	for _, root := range roots {
		cfg, err := d.Store.Load(root)
		if err != nil {
			return nil, fmt.Errorf("%s: %w", root, err)
		}
		var b bytes.Buffer
		enc := yaml.NewEncoder(&b)
		enc.SetIndent(2)
		if err := enc.Encode(cfg); err != nil {
			return nil, err
		}
		out = append(out, dashboard.ProjectSettings{Root: root, Name: filepath.Base(root),
			Path: d.Store.ConfigPath(root), YAML: b.String(), Stored: d.Store.Exists(root)})
	}
	return out, nil
}

// SaveProjectSettings validates and stores a project's workflow config.
func (d *Daemon) SaveProjectSettings(root, text string) error {
	if !filepath.IsAbs(root) {
		return errors.New("project root must be an absolute path")
	}
	if fi, err := os.Stat(root); err != nil || !fi.IsDir() {
		return fmt.Errorf("project %s does not exist", root)
	}
	cfg, err := workflow.Parse([]byte(text))
	if err != nil {
		return err
	}
	return d.Store.Save(root, cfg)
}

func (d *Daemon) backendsPath() string { return filepath.Join(d.Store.Home, "backends.yml") }

// BackendSettings returns the global backends.yml (the commented example when
// it does not exist yet).
func (d *Daemon) BackendSettings() (dashboard.FileSettings, error) {
	p := d.backendsPath()
	b, err := os.ReadFile(p)
	if os.IsNotExist(err) {
		return dashboard.FileSettings{Path: p, YAML: agent.Example}, nil
	}
	return dashboard.FileSettings{Path: p, YAML: string(b)}, err
}

// SaveBackendSettings validates and stores the global backends.yml.
func (d *Daemon) SaveBackendSettings(text string) error {
	p := d.backendsPath()
	if err := os.MkdirAll(filepath.Dir(p), 0o700); err != nil {
		return err
	}
	tmp := p + ".tmp"
	if err := os.WriteFile(tmp, []byte(text), 0o600); err != nil {
		return err
	}
	if _, err := agent.LoadRegistry(tmp); err != nil {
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

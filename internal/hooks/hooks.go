// Package hooks builds the Claude Code hook configuration that reports to bc.
package hooks

import (
	"encoding/json"
	"fmt"
	"os"
	"path/filepath"
)

// Events bc listens to. PreToolUse/PermissionRequest are added in later phases.
var Events = []string{"SessionStart", "UserPromptSubmit", "Stop", "Notification", "SessionEnd"}

func hookEntry(bcPath, event string) any {
	return []any{map[string]any{
		"hooks": []any{map[string]any{
			"type":    "command",
			"command": fmt.Sprintf("%q hook %s", bcPath, event),
		}},
	}}
}

// Settings returns a settings object containing only bc's hooks.
func Settings(bcPath string) map[string]any {
	h := map[string]any{}
	for _, e := range Events {
		h[e] = hookEntry(bcPath, e)
	}
	return map[string]any{"hooks": h}
}

// SettingsJSON is the value for `claude --settings`.
func SettingsJSON(bcPath string) string {
	b, _ := json.Marshal(Settings(bcPath))
	return string(b)
}

// Install merges bc's hooks into <dir>/.claude/settings.local.json, keeping
// everything else (and any other hooks) intact. It is idempotent.
func Install(dir, bcPath string) (string, error) {
	path := filepath.Join(dir, ".claude", "settings.local.json")
	cur := map[string]any{}
	if b, err := os.ReadFile(path); err == nil {
		if err := json.Unmarshal(b, &cur); err != nil {
			return path, fmt.Errorf("%s is not valid JSON: %w", path, err)
		}
	}
	hooks, _ := cur["hooks"].(map[string]any)
	if hooks == nil {
		hooks = map[string]any{}
	}
	for _, e := range Events {
		cmd := fmt.Sprintf("%q hook %s", bcPath, e)
		list, _ := hooks[e].([]any)
		if !contains(list, cmd) {
			list = append(list, hookEntry(bcPath, e).([]any)...)
		}
		hooks[e] = list
	}
	cur["hooks"] = hooks
	if err := os.MkdirAll(filepath.Dir(path), 0o755); err != nil {
		return path, err
	}
	out, _ := json.MarshalIndent(cur, "", "  ")
	return path, os.WriteFile(path, append(out, '\n'), 0o644)
}

func contains(list []any, cmd string) bool {
	for _, item := range list {
		m, _ := item.(map[string]any)
		hs, _ := m["hooks"].([]any)
		for _, h := range hs {
			hm, _ := h.(map[string]any)
			if hm["command"] == cmd {
				return true
			}
		}
	}
	return false
}

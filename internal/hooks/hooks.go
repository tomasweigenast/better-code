// Package hooks builds the Claude Code hook configuration that reports to bc.
package hooks

import (
	"encoding/json"
	"fmt"
	"os"
	"path/filepath"
)

// Events bc observes. PreToolUse (subagent denial) is added by Settings only.
var Events = []string{"SessionStart", "UserPromptSubmit", "Stop", "Notification", "SessionEnd"}

func hookEntry(bcPath, event string) any { return matcherEntry(bcPath, event, "") }

func matcherEntry(bcPath, event, matcher string) any {
	g := map[string]any{
		"hooks": []any{map[string]any{
			"type":    "command",
			"command": fmt.Sprintf("%q hook %s", bcPath, event),
		}},
	}
	if matcher != "" {
		g["matcher"] = matcher
	}
	return []any{g}
}

// SubagentTool is the name of Claude Code's native subagent tool.
const SubagentTool = "Agent"

// DenyNativeAgent is the PreToolUse decision that blocks a native subagent and
// points the model at `bc delegate`.
const DenyNativeAgent = `{"hookSpecificOutput":{"hookEventName":"PreToolUse","permissionDecision":"deny","permissionDecisionReason":"Native subagents are disabled in this project. Delegate through the CLI instead: bc delegate <role> --brief \"...\" (roles: review, tests, explore). It blocks and prints the result. See the bc-delegate skill."}}`

// Settings returns a settings object containing only bc's hooks.
func Settings(bcPath string) map[string]any {
	h := map[string]any{}
	for _, e := range Events {
		h[e] = hookEntry(bcPath, e)
	}
	// Only bc-managed sessions deny native subagents (bc hook is a no-op
	// elsewhere), so this is not part of Install.
	h["PreToolUse"] = matcherEntry(bcPath, "PreToolUse", SubagentTool)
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

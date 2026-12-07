// Package hooks builds the Claude Code hook configuration that reports to bc.
package hooks

import (
	"encoding/json"
	"fmt"
	"os"
	"path/filepath"

	"github.com/tomasweigenast/better-code/internal/prompts"
)

// Events bc observes. PermissionRequest only reports (never decides), so the
// TUI still shows its dialog. PreToolUse, PostToolUse and PreCompact (live
// activity, subagent denial) are added by Settings only.
var Events = []string{"SessionStart", "UserPromptSubmit", "Stop", "Notification", "SessionEnd", "PermissionRequest"}

// AllTools is the matcher of hooks that see every tool call.
const AllTools = "*"

// Entry is one hook: run Command on Event (for tools matching Matcher).
type Entry struct {
	Event   string
	Matcher string
	Command string
}

// Command is the hook command for event.
func Command(bcPath, event string) string { return fmt.Sprintf("%q hook %s", bcPath, event) }

func (e Entry) group() map[string]any {
	g := map[string]any{
		"hooks": []any{map[string]any{"type": "command", "command": e.Command}},
	}
	if e.Matcher != "" {
		g["matcher"] = e.Matcher
	}
	return g
}

// SubagentTool is the name of Claude Code's native subagent tool.
const SubagentTool = "Agent"

// AskTool is Claude Code's tool to ask the user; bc sessions use bc ask instead.
const AskTool = "AskUserQuestion"

// DenyAsk is the PreToolUse decision that blocks AskUserQuestion and points
// Claude at bc ask (reason: prompt "hooks.deny_ask").
func DenyAsk() string { return Deny(prompts.Render("hooks.deny_ask", nil)) }

// DenyNativeAgent is the PreToolUse decision that blocks a native subagent and
// points Claude at bc delegate (reason: prompt "hooks.deny_agent").
func DenyNativeAgent() string { return Deny(prompts.Render("hooks.deny_agent", nil)) }

// EventEntries are the observing hooks (Events).
func EventEntries(bcPath string) []Entry {
	var es []Entry
	for _, e := range Events {
		es = append(es, Entry{Event: e, Command: Command(bcPath, e)})
	}
	return es
}

// ReadGuardEntry is the PreToolUse hook that blocks unbounded reads of big files.
func ReadGuardEntry(bcPath string) Entry {
	return Entry{Event: "PreToolUse", Matcher: ReadGuardMatcher, Command: Command(bcPath, "PreToolUse")}
}

// StatusLineCommand is the statusLine command of bc sessions.
func StatusLineCommand(bcPath string) string { return fmt.Sprintf("%q statusline", bcPath) }

// Settings returns a settings object containing only bc's hooks and status
// line (for bc sessions).
func Settings(bcPath string) map[string]any {
	es := append(EventEntries(bcPath),
		// One PreToolUse hook for every tool: it denies native subagents and
		// AskUserQuestion (bc sessions only, so not part of Install), runs the
		// read guard (Read|Bash), and reports the rest as live activity.
		Entry{Event: "PreToolUse", Matcher: AllTools, Command: Command(bcPath, "PreToolUse")},
		Entry{Event: "PostToolUse", Matcher: AllTools, Command: Command(bcPath, "PostToolUse")},
		Entry{Event: "PreCompact", Command: Command(bcPath, "PreCompact")})
	h := map[string]any{}
	for _, e := range es {
		list, _ := h[e.Event].([]any)
		h[e.Event] = append(list, e.group())
	}
	return map[string]any{"hooks": h,
		// Reports context and cost to the daemon; wraps the user's own statusLine.
		"statusLine": map[string]any{"type": "command", "command": StatusLineCommand(bcPath), "padding": 0}}
}

// SettingsJSON is the value for `claude --settings`.
func SettingsJSON(bcPath string) string {
	b, _ := json.Marshal(Settings(bcPath))
	return string(b)
}

// Install merges bc's observing hooks into <dir>/.claude/settings.local.json,
// keeping everything else (and any other hooks) intact. It is idempotent.
func Install(dir, bcPath string) (string, error) {
	path := filepath.Join(dir, ".claude", "settings.local.json")
	_, err := Merge(path, EventEntries(bcPath))
	return path, err
}

func load(path string) (map[string]any, os.FileMode, error) {
	cur := map[string]any{}
	mode := os.FileMode(0o644)
	b, err := os.ReadFile(path)
	if os.IsNotExist(err) {
		return cur, mode, nil
	}
	if err != nil {
		return nil, mode, err
	}
	if fi, err := os.Stat(path); err == nil {
		mode = fi.Mode().Perm()
	}
	if len(b) > 0 {
		if err := json.Unmarshal(b, &cur); err != nil {
			return nil, mode, fmt.Errorf("%s is not valid JSON: %w", path, err)
		}
	}
	if h, ok := cur["hooks"]; ok {
		if _, ok := h.(map[string]any); !ok {
			return nil, mode, fmt.Errorf("%s: hooks is not an object", path)
		}
	}
	return cur, mode, nil
}

// has reports whether list contains a group with matcher m running cmd.
func has(list []any, m, cmd string) bool {
	for _, item := range list {
		g, _ := item.(map[string]any)
		gm, _ := g["matcher"].(string)
		if gm != m {
			continue
		}
		hs, _ := g["hooks"].([]any)
		for _, h := range hs {
			hm, _ := h.(map[string]any)
			if hm["command"] == cmd {
				return true
			}
		}
	}
	return false
}

// Plan reports which entries Merge would add to path.
func Plan(path string, entries []Entry) ([]Entry, error) {
	cur, _, err := load(path)
	if err != nil {
		return nil, err
	}
	hooks, _ := cur["hooks"].(map[string]any)
	var missing []Entry
	for _, e := range entries {
		list, _ := hooks[e.Event].([]any)
		if !has(list, e.Matcher, e.Command) {
			missing = append(missing, e)
		}
	}
	return missing, nil
}

// Merge adds the entries that are missing from the settings file at path.
// It is idempotent and keeps every other key and hook.
func Merge(path string, entries []Entry) (added int, err error) {
	cur, mode, err := load(path)
	if err != nil {
		return 0, err
	}
	hooks, _ := cur["hooks"].(map[string]any)
	if hooks == nil {
		hooks = map[string]any{}
	}
	for _, e := range entries {
		list, _ := hooks[e.Event].([]any)
		if !has(list, e.Matcher, e.Command) {
			list = append(list, e.group())
			added++
		}
		hooks[e.Event] = list
	}
	if added == 0 {
		return 0, nil
	}
	cur["hooks"] = hooks
	return added, write(path, cur, mode)
}

// Unmerge removes the given entries (exact matcher and command) from path.
// Groups and events left empty are deleted.
func Unmerge(path string, entries []Entry) (removed int, err error) {
	if _, err := os.Stat(path); os.IsNotExist(err) {
		return 0, nil
	}
	cur, mode, err := load(path)
	if err != nil {
		return 0, err
	}
	hooks, _ := cur["hooks"].(map[string]any)
	for _, e := range entries {
		list, _ := hooks[e.Event].([]any)
		var keep []any
		for _, item := range list {
			g, _ := item.(map[string]any)
			gm, _ := g["matcher"].(string)
			hs, _ := g["hooks"].([]any)
			if gm == e.Matcher {
				var kh []any
				for _, h := range hs {
					if hm, _ := h.(map[string]any); hm["command"] == e.Command {
						removed++
						continue
					}
					kh = append(kh, h)
				}
				if len(kh) == 0 {
					continue
				}
				g["hooks"] = kh
			}
			keep = append(keep, item)
		}
		if len(keep) == 0 {
			delete(hooks, e.Event)
		} else {
			hooks[e.Event] = keep
		}
	}
	if removed == 0 {
		return 0, nil
	}
	if len(hooks) == 0 {
		delete(cur, "hooks")
	}
	if len(cur) == 0 {
		return removed, os.Remove(path)
	}
	return removed, write(path, cur, mode)
}

// write saves v atomically (temp file + rename).
func write(path string, v any, mode os.FileMode) error {
	if err := os.MkdirAll(filepath.Dir(path), 0o755); err != nil {
		return err
	}
	out, err := json.MarshalIndent(v, "", "  ")
	if err != nil {
		return err
	}
	tmp, err := os.CreateTemp(filepath.Dir(path), ".settings-*.tmp")
	if err != nil {
		return err
	}
	defer os.Remove(tmp.Name())
	if _, err := tmp.Write(append(out, '\n')); err != nil {
		tmp.Close()
		return err
	}
	if err := tmp.Chmod(mode); err != nil {
		tmp.Close()
		return err
	}
	if err := tmp.Close(); err != nil {
		return err
	}
	return os.Rename(tmp.Name(), path)
}

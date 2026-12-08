package hooks

import (
	"encoding/json"
	"path/filepath"
	"strings"

	"github.com/tomasweigenast/better-code/internal/prompts"
)

// WriteGuard denies Write/Edit calls into bc's home (plans, config, state) and
// into ad-hoc `.plan/` dirs: plan sources and inter-agent notes go through bc
// commands. It returns the deny JSON or "".
func WriteGuard(payload []byte, home string) string {
	var c toolCall
	if json.Unmarshal(payload, &c) != nil || c.ToolInput.FilePath == "" {
		return ""
	}
	f := c.ToolInput.FilePath
	if !filepath.IsAbs(f) {
		f = filepath.Join(c.Cwd, f)
	}
	f = filepath.Clean(f)
	planDir := false
	for _, p := range strings.Split(filepath.ToSlash(f), "/") {
		if p == ".plan" {
			planDir = true
		}
	}
	if !planDir && (home == "" || !inside(filepath.Clean(home), f)) {
		return ""
	}
	return Deny(prompts.Render("hooks.write_guard", map[string]any{"File": c.ToolInput.FilePath}))
}

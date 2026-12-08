package hooks

import (
	"encoding/json"
	"path/filepath"
	"strings"

	"github.com/tomasweigenast/better-code/internal/prompts"
)

// WriteGuard denies Write/Edit calls into bc's home (plans, config, state) and
// writes of execution plan sources (plan.yml) anywhere: plans go through
// `bc plan new|put`. A repo's own docs dirs (e.g. `.plan/`) stay writable, so
// agents can keep project records there. It returns the deny JSON or "".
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
	base := strings.ToLower(filepath.Base(f))
	planSource := base == "plan.yml" || base == "plan.yaml"
	if !planSource && (home == "" || !inside(filepath.Clean(home), f) || inWorktree(filepath.Clean(home), f)) {
		return ""
	}
	return Deny(prompts.Render("hooks.write_guard", map[string]any{"File": c.ToolInput.FilePath}))
}

// inWorktree reports whether f is inside a plan stage's worktree
// (<home>/projects/<project>/worktrees/<plan>/<stage>/...): that is the
// stage's checkout, not bc state.
func inWorktree(home, f string) bool {
	rel, err := filepath.Rel(home, f)
	if err != nil {
		return false
	}
	parts := strings.Split(filepath.ToSlash(rel), "/")
	return len(parts) > 5 && parts[0] == "projects" && parts[2] == "worktrees"
}

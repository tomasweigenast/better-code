// Package agent runs headless sub-agents on behalf of a Claude session.
package agent

import (
	"context"
	"fmt"
	"io"
	"os"
	"os/exec"
	"strings"

	"github.com/tomasweigenast/better-code/internal/prompts"
)

// Role is a named job a delegated agent can do.
type Role struct {
	Name    string
	System  string   // appended to the agent's system prompt; empty uses the registry
	Model   string   // default model alias
	Effort  string   // default effort level
	Allowed []string // tool allowlist (claude --allowedTools syntax)
	Edits   bool     // may modify files
	// Internal roles are used by plans only and not offered by bc delegate.
	Internal bool
}

var readOnly = []string{
	"Read", "Grep", "Glob",
	"Bash(git diff:*)", "Bash(git status:*)", "Bash(git log:*)", "Bash(git show:*)", "Bash(ls:*)",
}

var gitTools = []string{"Bash(git add:*)", "Bash(git commit:*)", "Bash(git restore:*)", "Bash(git checkout:*)"}

// Roles are the built-in roles. Their system prompts come from the prompts
// registry (key "role.<name>"), so they can be overridden in prompts.yml.
var Roles = map[string]Role{
	"review":    {Name: "review", Model: "sonnet", Effort: "high", Allowed: readOnly},
	"tests":     {Name: "tests", Model: "sonnet", Effort: "medium", Edits: true, Allowed: append([]string{"Edit", "Write", "Bash"}, readOnly...)},
	"read":      {Name: "read", Model: "sonnet", Effort: "low", Allowed: readOnly},
	"analyze":   {Name: "analyze", Model: "sonnet", Effort: "medium", Allowed: readOnly},
	"implement": {Name: "implement", Model: "sonnet", Effort: "medium", Edits: true, Allowed: append([]string{"Edit", "Write", "MultiEdit", "NotebookEdit", "Bash", "WebFetch"}, readOnly...)},
	"explore":   {Name: "explore", Model: "sonnet", Effort: "low", Allowed: readOnly},
	// Plan internals: resolving dependency-merge conflicts and committing headless stages.
	"merge":  {Name: "merge", Internal: true, Model: "sonnet", Effort: "medium", Edits: true, Allowed: append([]string{"Edit", "Write", "MultiEdit", "Bash(git add:*)", "Bash(git checkout --ours:*)", "Bash(git checkout --theirs:*)", "Bash(git rm:*)", "Bash(bc ask:*)"}, readOnly...)},
	"commit": {Name: "commit", Internal: true, Model: "haiku", Effort: "low", Allowed: append(append([]string{}, gitTools...), readOnly...)},
}

// Prompt is the role's system prompt: System when set, else the registry's
// "role.<name>" prompt.
func (r Role) Prompt() string {
	if r.System != "" {
		return r.System
	}
	if _, ok := prompts.Get("role." + r.Name); ok {
		return prompts.Render("role."+r.Name, nil)
	}
	return ""
}

// Request is one delegation.
type Request struct {
	Role   Role
	Brief  string
	Dir    string
	Model  string // overrides Role.Model when set
	Effort string // overrides Role.Effort when set
	// Out, if set, receives the agent's raw output while it runs.
	Out io.Writer
}

// Backend runs a Request and returns the agent's final answer.
type Backend interface {
	Name() string
	Run(ctx context.Context, r Request) (string, error)
}

// Claude runs `claude -p`.
type Claude struct {
	Bin string // default "claude"
}

func (Claude) Name() string { return "claude" }

// Args builds the claude arguments for r (the brief goes on stdin).
func (c Claude) Args(r Request) []string {
	model, effort := r.Role.Model, r.Role.Effort
	if r.Model != "" {
		model = r.Model
	}
	if r.Effort != "" {
		effort = r.Effort
	}
	args := []string{"-p", "--output-format", "text", "--no-session-persistence",
		"--append-system-prompt", r.Role.Prompt(),
		// a delegated agent must not spawn further agents, and asks through
		// bc ask (nobody answers AskUserQuestion in -p mode)
		"--disallowedTools", "Agent,AskUserQuestion"}
	if model != "" {
		args = append(args, "--model", model)
	}
	if effort != "" {
		args = append(args, "--effort", effort)
	}
	if len(r.Role.Allowed) > 0 {
		args = append(args, "--allowedTools", strings.Join(r.Role.Allowed, ","))
	}
	if r.Role.Edits {
		args = append(args, "--permission-mode", "acceptEdits")
	}
	return args
}

func (c Claude) Run(ctx context.Context, r Request) (string, error) {
	bin := c.Bin
	if bin == "" {
		bin = "claude"
	}
	cmd := exec.CommandContext(ctx, bin, c.Args(r)...)
	cmd.Dir = r.Dir
	cmd.Stdin = strings.NewReader(r.Brief)
	cmd.Env = append(childEnv(os.Environ()), "BC_DELEGATED=1")
	out, err := runCmd(cmd, r.Out)
	if err != nil {
		return out, fmt.Errorf("%s: %w", bin, err)
	}
	return strings.TrimSpace(out), nil
}

// childEnv drops BC_SESSION_ID so the child's hooks don't report as the
// parent session.
func childEnv(env []string) []string {
	var out []string
	for _, e := range env {
		if !strings.HasPrefix(e, "BC_SESSION_ID=") && !strings.HasPrefix(e, "BC_DELEGATED=") {
			out = append(out, e)
		}
	}
	return out
}

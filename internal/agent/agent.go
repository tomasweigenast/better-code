// Package agent runs headless sub-agents on behalf of a Claude session.
package agent

import (
	"context"
	"fmt"
	"io"
	"os"
	"os/exec"
	"slices"
	"strings"
	"syscall"
	"time"

	"github.com/tomasweigenast/better-code/internal/prompts"
	"github.com/tomasweigenast/better-code/internal/tlog"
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

// runsCommands reports whether the role may run arbitrary shell commands.
func (r Role) runsCommands() bool { return slices.Contains(r.Allowed, "Bash") }

var readOnly = []string{
	"Read", "Grep", "Glob",
	"Bash(git diff:*)", "Bash(git status:*)", "Bash(git log:*)", "Bash(git show:*)", "Bash(ls:*)",
	"Bash(bc note:*)", "Bash(bc result:*)",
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
	// Custom workflow steps (their instructions come in the brief).
	"step":      {Name: "step", Internal: true, Model: "sonnet", Effort: "medium", Allowed: append([]string{"Bash"}, readOnly...)},
	"step-edit": {Name: "step-edit", Internal: true, Model: "sonnet", Effort: "medium", Edits: true, Allowed: append([]string{"Edit", "Write", "MultiEdit", "Bash"}, readOnly...)},
	// Plan internals: resolving dependency-merge conflicts and committing headless stages.
	"merge": {Name: "merge", Internal: true, Model: "sonnet", Effort: "medium", Edits: true, Allowed: append([]string{"Edit", "Write", "MultiEdit", "Bash(git add:*)", "Bash(git checkout --ours:*)", "Bash(git checkout --theirs:*)", "Bash(git rm:*)", "Bash(bc ask:*)"}, readOnly...)},
	// Memory extraction and the LLM recall step (no bc commands but propose).
	"memory": {Name: "memory", Internal: true, Model: "haiku", Effort: "low", Allowed: []string{"Bash(bc memory propose:*)"}},
	// Codebase scan (`bc memory scan`): reads the repo and proposes memories.
	"memory-scan": {Name: "memory-scan", Internal: true, Model: "sonnet", Effort: "medium", Allowed: []string{
		"Read", "Grep", "Glob", "Bash(git log:*)", "Bash(git show:*)", "Bash(git blame:*)", "Bash(ls:*)", "Bash(bc memory propose:*)"}},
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
	ACPPolicy  string
	ApproveACP func(context.Context, string) bool
	Role       Role
	Brief      string
	Dir        string
	Model      string // overrides Role.Model when set
	Effort     string // overrides Role.Effort when set
	// Out, if set, receives the agent's raw output while it runs.
	Out io.Writer
	// Name identifies the agent to bc commands it runs (BC_ROLE); default Role.Name.
	Name string
	// Backend is the backend running the request: with the model it tells bc
	// commands who the agent is (BC_AGENT=backend/model, the author of notes).
	Backend string
	// ProcessGroup lets the daemon stop a check and the subprocesses it started.
	ProcessGroup bool
	// IdleTimeout stops the run (an *Unavailable error) when the agent writes
	// nothing for this long; 0 disables it. Usage limit messages are always
	// watched.
	IdleTimeout time.Duration
	// OnStall is the stall policy (StallAsk, StallFallback, StallFail): with
	// ask or fail a Chain returns an *Unavailable error instead of moving on
	// to its fallback ("" behaves like fallback).
	OnStall string
	// Recorder, if set, records what the agent did (for a handoff).
	Recorder *Recorder
	// Context is background the agent gets before its brief (the project's
	// memories). It is kept apart from Brief so a handoff does not repeat it.
	Context string
	// Env are extra environment variables for the agent (e.g. the memory
	// source of an extraction).
	Env []string
}

// Input is what a backend receives after its system prompt: the context,
// then the brief.
func (r Request) Input() string {
	if r.Context == "" {
		return r.Brief
	}
	return r.Context + "\n\n" + r.Brief
}

func agentCommand(ctx context.Context, group bool, bin string, args ...string) *exec.Cmd {
	cmd := exec.CommandContext(ctx, bin, args...)
	if group {
		cmd.SysProcAttr = &syscall.SysProcAttr{Setpgid: true}
		cmd.Cancel = func() error {
			err := syscall.Kill(-cmd.Process.Pid, syscall.SIGKILL)
			if err == syscall.ESRCH {
				return os.ErrProcessDone
			}
			return err
		}
		cmd.WaitDelay = 2 * time.Second
	}
	return cmd
}

// procID returns cmd's PID once it started (0 before), for tlog.WithPID.
func procID(cmd *exec.Cmd) func() int {
	return func() int {
		if cmd.Process == nil {
			return 0
		}
		return cmd.Process.Pid
	}
}

// env is what bc tells a delegated agent about itself.
func (r Request) env() []string {
	name := r.Name
	if name == "" {
		name = r.Role.Name
	}
	env := []string{"BC_DELEGATED=1", "BC_ROLE=" + name}
	if a := r.AgentLabel(); a != "" {
		env = append(env, "BC_AGENT="+a)
	}
	return append(env, r.Env...)
}

// AgentLabel is "backend/model" (or just the backend) of r; "" without a
// backend.
func (r Request) AgentLabel() string {
	if r.Backend == "" {
		return ""
	}
	model := r.Model
	if model == "" {
		model = r.Role.Model
	}
	if model == "" {
		return r.Backend
	}
	return r.Backend + "/" + model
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
	// stream-json (needs --verbose with -p) lets bc show progress live
	// instead of a silent log until the run ends.
	args := []string{"-p", "--output-format", "stream-json", "--verbose", "--no-session-persistence",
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
	ctx, r, finish := watch(ctx, r, c.Name())
	return finish(c.run(ctx, r))
}

func (c Claude) run(ctx context.Context, r Request) (string, error) {
	bin := c.Bin
	if bin == "" {
		bin = "claude"
	}
	cmd := agentCommand(ctx, r.ProcessGroup, bin, c.Args(r)...)
	r.Out = tlog.WithPID(r.Out, procID(cmd))
	cmd.Dir = r.Dir
	cmd.Stdin = strings.NewReader(r.Input())
	cmd.Env = append(childEnv(os.Environ()), r.env()...)
	stdout, err := cmd.StdoutPipe()
	if err != nil {
		return "", err
	}
	var errb strings.Builder
	cmd.Stderr = &errb
	if r.Out != nil {
		cmd.Stderr = io.MultiWriter(&errb, r.Out)
	}
	if err := cmd.Start(); err != nil {
		return "", fmt.Errorf("%s: %w", bin, err)
	}
	ans, failed, rerr := renderStream(stdout, r.Out)
	if err := cmd.Wait(); err != nil {
		return ans, fmt.Errorf("%s: %w: %s", bin, err, strings.TrimSpace(errb.String()))
	}
	if rerr != nil {
		return ans, fmt.Errorf("%s: reading output: %w", bin, rerr)
	}
	if failed {
		return ans, fmt.Errorf("%s: the run ended with an error: %s", bin, ans)
	}
	return ans, nil
}

// childEnv drops BC_SESSION_ID so the child's hooks don't report as the
// parent session.
func childEnv(env []string) []string {
	var out []string
	for _, e := range env {
		if !strings.HasPrefix(e, "BC_SESSION_ID=") && !strings.HasPrefix(e, "BC_DELEGATED=") && !strings.HasPrefix(e, "BC_ROLE=") {
			out = append(out, e)
		}
	}
	return out
}

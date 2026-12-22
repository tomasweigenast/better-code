package memory

import (
	"bytes"
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"os"
	"os/exec"
	"path/filepath"
	"strings"
)

// Claude runs one recall step with the claude CLI, the way the engram
// evaluation did: a model with no tools, no session saved, a system prompt,
// the query and memories on stdin, and an empty working directory so no
// project settings, CLAUDE.md or bc hooks apply. BC_* variables are not
// passed to the child. HOME is kept: the child uses the user's login.
type Claude struct {
	Bin    string // the claude executable (default "claude")
	Model  string // e.g. "haiku"
	Dir    string // the empty working directory
	MaxUSD string // per-call budget cap in US dollars (default "0.10")
}

// Run asks the model. The answer's cost comes from the CLI's JSON output.
func (c Claude) Run(ctx context.Context, system, user string) (Answer, error) {
	bin := c.Bin
	if bin == "" {
		bin = "claude"
	}
	path, err := exec.LookPath(bin)
	if err != nil {
		return Answer{}, fmt.Errorf("claude is not installed: %w", err)
	}
	if c.Dir == "" {
		return Answer{}, errors.New("claude: no working directory")
	}
	if err := os.MkdirAll(c.Dir, 0o755); err != nil {
		return Answer{}, err
	}
	model, maxUSD := c.Model, c.MaxUSD
	if model == "" {
		model = "haiku"
	}
	if maxUSD == "" {
		maxUSD = "0.10"
	}
	args := []string{"-p", "--model", model, "--output-format", "json", "--tools", "",
		"--no-session-persistence", "--max-budget-usd", maxUSD, "--system-prompt", system}
	cmd := exec.CommandContext(ctx, path, args...)
	cmd.Dir = c.Dir
	cmd.Stdin = strings.NewReader(user)
	cmd.Env = withoutBC(os.Environ())
	var stdout, stderr bytes.Buffer
	cmd.Stdout, cmd.Stderr = &stdout, &stderr
	runErr := cmd.Run()

	var out struct {
		Result  string  `json:"result"`
		IsError bool    `json:"is_error"`
		Cost    float64 `json:"total_cost_usd"`
	}
	parseErr := json.Unmarshal(stdout.Bytes(), &out)
	if ctx.Err() != nil {
		return Answer{}, ctx.Err()
	}
	if runErr != nil || parseErr != nil || out.IsError {
		return Answer{CostUSD: out.Cost}, claudeError(out.Result, stderr.String(), out.IsError || parseErr == nil)
	}
	return Answer{Text: out.Result, CostUSD: out.Cost}, nil
}

// claudeError is a one-line message from a failed claude call: the CLI's own
// error text (its JSON "result"), or the first line of stderr. Its stdout is
// never passed on (it may be raw JSON).
func claudeError(result, stderr string, jsonOK bool) error {
	msg := ""
	switch {
	case jsonOK && strings.TrimSpace(result) != "":
		msg = result
	case strings.TrimSpace(stderr) != "":
		msg = stderr
	}
	if i := strings.IndexByte(strings.TrimSpace(msg), '\n'); i >= 0 {
		msg = strings.TrimSpace(msg)[:i] // the first line only
	}
	msg = Redact(strings.Join(strings.Fields(msg), " "))
	if msg == "" {
		return errors.New("claude failed")
	}
	if r := []rune(msg); len(r) > 160 {
		msg = string(r[:160]) + "…"
	}
	return fmt.Errorf("claude: %s", msg)
}

// withoutBC drops the BC_* variables from an environment.
func withoutBC(env []string) []string {
	out := make([]string, 0, len(env))
	for _, kv := range env {
		if !strings.HasPrefix(kv, "BC_") {
			out = append(out, kv)
		}
	}
	return out
}

// RecallDir is the empty working directory of the recall steps, under the
// bc home (never inside a project).
func RecallDir(home string) string { return filepath.Join(home, "memory", "recall-cwd") }

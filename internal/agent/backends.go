package agent

import (
	"bytes"
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"os"
	"os/exec"
	"path/filepath"
	"regexp"
	"slices"
	"sort"
	"strconv"
	"strings"
	"time"

	"gopkg.in/yaml.v3"

	"github.com/tomasweigenast/better-code/internal/tlog"
)

// ExecSpec describes a headless CLI backend (opencode, cmd, codex, gemini...).
//
// Placeholders in Args: {model}, {effort}, {dir}, {prompt}. An argument that
// expands to "" is dropped together with the flag right before it, so
// `[--model, "{model}"]` disappears when no model is set.
type ExecSpec struct {
	Transport        string            `yaml:"transport,omitempty" json:"transport,omitempty"`
	ACPPolicy        string            `yaml:"acp_policy,omitempty" json:"acp_policy,omitempty"`
	ACPAllowCommands []string          `yaml:"acp_allow_commands,omitempty" json:"acp_allow_commands,omitempty"`
	Command          string            `yaml:"command" json:"command"`
	Args             []string          `yaml:"args,omitempty" json:"args,omitempty"`
	EditArgs         []string          `yaml:"edit_args,omitempty" json:"edit_args,omitempty"` // appended when the role may edit files
	RunArgs          []string          `yaml:"run_args,omitempty" json:"run_args,omitempty"`   // appended when the role runs shell commands (Bash)
	Input            string            `yaml:"input,omitempty" json:"input,omitempty"`         // stdin (default) | argument
	Model            string            `yaml:"model,omitempty" json:"model,omitempty"`         // used when the request sets none
	Models           map[string]string `yaml:"models,omitempty" json:"models,omitempty"`       // alias -> backend model (e.g. opus -> anthropic/claude-opus-5-5)
	Efforts          []string          `yaml:"efforts,omitempty" json:"efforts,omitempty"`
	DefaultEffort    string            `yaml:"default_effort,omitempty" json:"default_effort,omitempty"`
	Timeout          string            `yaml:"timeout,omitempty" json:"timeout,omitempty"`
	IdleTimeout      string            `yaml:"idle_timeout,omitempty" json:"idle_timeout,omitempty"` // overrides the global agent_idle_minutes
	Env              EnvSpec           `yaml:"env,omitempty" json:"env"`
	Response         ResponseSpec      `yaml:"response,omitempty" json:"response"`
	Fallback         []string          `yaml:"fallback,omitempty" json:"fallback,omitempty"`
}

// EnvSpec controls the child environment. With no Inherit list everything is
// inherited (minus BC_SESSION_ID).
type EnvSpec struct {
	Inherit []string          `yaml:"inherit,omitempty" json:"inherit,omitempty"`
	Values  map[string]string `yaml:"values,omitempty" json:"values,omitempty"`
}

// ResponseSpec extracts the answer from stdout.
type ResponseSpec struct {
	Format  string            `yaml:"format,omitempty" json:"format,omitempty"`   // text (default) | json | jsonl
	Pointer string            `yaml:"pointer,omitempty" json:"pointer,omitempty"` // JSON pointer to the answer text
	Match   map[string]string `yaml:"match,omitempty" json:"match,omitempty"`     // jsonl: pointer -> value equality filter
	Take    string            `yaml:"take,omitempty" json:"take,omitempty"`       // jsonl: last (default) | concat
}

// Validate checks a spec.
func (s ExecSpec) Validate(name string) error {
	if s.Command == "" {
		return fmt.Errorf("backend %s: command is required", name)
	}
	switch s.Transport {
	case "":
		if s.ACPPolicy != "" || len(s.ACPAllowCommands) > 0 {
			return fmt.Errorf("backend %s: ACP permissions require transport: acp", name)
		}
	case "acp":
		if !ValidACPPolicy(s.ACPPolicy) {
			return fmt.Errorf("backend %s: invalid acp_policy %q", name, s.ACPPolicy)
		}
		if s.Input != "" || len(s.EditArgs) > 0 || len(s.RunArgs) > 0 || s.Response.Format != "" {
			return fmt.Errorf("backend %s: ACP manages input, edit permissions and output", name)
		}
		for _, arg := range s.Args {
			if strings.Contains(arg, "{prompt}") || arg == "-p" || arg == "--print" ||
				arg == "--yolo" || arg == "--dangerously-skip-permissions" ||
				strings.HasPrefix(arg, "--permission-mode") || arg == "--accept-edits" {
				return fmt.Errorf("backend %s: incompatible ACP argument %q", name, arg)
			}
		}
		for _, command := range s.ACPAllowCommands {
			if strings.TrimSpace(command) == "" {
				return fmt.Errorf("backend %s: empty ACP allowlisted command", name)
			}
		}
	default:
		return fmt.Errorf("backend %s: unknown transport %q", name, s.Transport)
	}
	switch s.Input {
	case "", "stdin":
	case "argument":
		n := 0
		for _, a := range s.Args {
			n += strings.Count(a, "{prompt}")
		}
		if n != 1 {
			return fmt.Errorf("backend %s: input argument needs exactly one {prompt} in args", name)
		}
	default:
		return fmt.Errorf("backend %s: input %q (stdin, argument)", name, s.Input)
	}
	switch s.Response.Format {
	case "", "text":
	case "json", "jsonl":
		if s.Response.Pointer == "" {
			return fmt.Errorf("backend %s: response.pointer is required for %s", name, s.Response.Format)
		}
	default:
		return fmt.Errorf("backend %s: response.format %q (text, json, jsonl)", name, s.Response.Format)
	}
	if s.Response.Take != "" && s.Response.Take != "last" && s.Response.Take != "concat" {
		return fmt.Errorf("backend %s: response.take %q (last, concat)", name, s.Response.Take)
	}
	if len(s.Efforts) > 0 || s.DefaultEffort != "" {
		if !s.usesEffort() {
			return fmt.Errorf("backend %s: efforts and default_effort require ACP or {effort} in args", name)
		}
		seen := map[string]bool{}
		for _, effort := range s.Efforts {
			if effort == "" || strings.TrimSpace(effort) != effort || seen[effort] {
				return fmt.Errorf("backend %s: empty, duplicate or untrimmed effort %q", name, effort)
			}
			seen[effort] = true
		}
		if s.DefaultEffort != "" && !seen[s.DefaultEffort] {
			return fmt.Errorf("backend %s: default_effort %q must be listed in efforts", name, s.DefaultEffort)
		}
	}
	if s.Timeout != "" {
		if _, err := time.ParseDuration(s.Timeout); err != nil {
			return fmt.Errorf("backend %s: timeout: %w", name, err)
		}
	}
	if s.IdleTimeout != "" {
		if _, err := time.ParseDuration(s.IdleTimeout); err != nil {
			return fmt.Errorf("backend %s: idle_timeout: %w", name, err)
		}
	}
	return nil
}

// Exec runs an ExecSpec.
type Exec struct {
	ID   string
	Spec ExecSpec
}

func (e Exec) Name() string { return e.ID }

func (e Exec) model(r Request) string {
	m := r.Model // role defaults are claude aliases: only explicit models apply
	if m == "" {
		m = e.Spec.Model
	}
	if t, ok := e.Spec.Models[m]; ok {
		m = t
	}
	return m
}

// Prompt is what a non-claude backend receives: the role instructions and the brief.
func Prompt(r Request) string {
	sys := r.Role.Prompt()
	if sys == "" {
		return r.Input()
	}
	return sys + "\n\n---\n\n" + r.Input()
}

func (s ExecSpec) usesEffort() bool {
	if s.Transport == "acp" {
		return true
	}
	for _, arg := range s.Args {
		if strings.Contains(arg, "{effort}") {
			return true
		}
	}
	return false
}

func (e Exec) effort(r Request) string {
	if r.Effort != "" {
		return r.Effort
	}
	if e.Spec.DefaultEffort != "" {
		return e.Spec.DefaultEffort
	}
	if len(e.Spec.Efforts) == 0 || slices.Contains(e.Spec.Efforts, r.Role.Effort) {
		return r.Role.Effort
	}
	return ""
}

// Args expands the spec's arguments for r.
func (e Exec) Args(r Request) []string {
	effort := e.effort(r)
	repl := strings.NewReplacer("{model}", e.model(r), "{effort}", effort, "{dir}", r.Dir, "{prompt}", Prompt(r))
	var out []string
	for _, a := range e.Spec.Args {
		v := repl.Replace(a)
		if (v == "" && a != "") || (effort == "" && strings.Contains(a, "{effort}")) {
			if n := len(out); n > 0 && !strings.HasPrefix(a, "-") && strings.HasPrefix(out[n-1], "-") {
				out = out[:n-1]
			}
			continue
		}
		out = append(out, v)
	}
	if r.Role.Edits {
		out = append(out, e.Spec.EditArgs...)
	}
	if r.Role.runsCommands() {
		out = append(out, e.Spec.RunArgs...)
	}
	return out
}

func (e Exec) env() []string {
	var env []string
	if len(e.Spec.Env.Inherit) == 0 {
		env = childEnv(os.Environ())
	} else {
		for _, k := range e.Spec.Env.Inherit {
			if v, ok := os.LookupEnv(k); ok && k != "BC_SESSION_ID" {
				env = append(env, k+"="+v)
			}
		}
	}
	keys := make([]string, 0, len(e.Spec.Env.Values))
	for k := range e.Spec.Env.Values {
		keys = append(keys, k)
	}
	sort.Strings(keys)
	for _, k := range keys {
		env = append(env, k+"="+e.Spec.Env.Values[k])
	}
	return append(env, "NO_COLOR=1")
}

func (e Exec) validateEffort(effort string) error {
	if effort != "" && len(e.Spec.Efforts) > 0 && !slices.Contains(e.Spec.Efforts, effort) {
		return fmt.Errorf("backend %s: unsupported effort %q (allowed: %s)", e.ID, effort, strings.Join(e.Spec.Efforts, ", "))
	}
	return nil
}

func (e Exec) Run(ctx context.Context, r Request) (string, error) {
	if err := e.validateEffort(r.Effort); err != nil {
		return "", err
	}
	switch {
	case e.Spec.IdleTimeout != "":
		r.IdleTimeout, _ = time.ParseDuration(e.Spec.IdleTimeout)
	case !e.streams():
		r.IdleTimeout = 0 // silent until it ends: silence says nothing
	}
	ctx, r, finish := watch(ctx, r, e.ID)
	return finish(e.run(ctx, r))
}

func (e Exec) run(ctx context.Context, r Request) (string, error) {
	if e.Spec.Timeout != "" {
		d, _ := time.ParseDuration(e.Spec.Timeout)
		var cancel context.CancelFunc
		ctx, cancel = context.WithTimeout(ctx, d)
		defer cancel()
	}
	if e.Spec.Transport == "acp" {
		return e.runACP(ctx, r)
	}
	cmd := agentCommand(ctx, r.ProcessGroup, e.Spec.Command, e.Args(r)...)
	r.Out = tlog.WithPID(r.Out, procID(cmd))
	cmd.Dir = r.Dir
	cmd.Env = append(e.env(), r.env()...)
	if e.Spec.Input != "argument" {
		cmd.Stdin = strings.NewReader(Prompt(r))
	}
	// Structured backends can render progress while the final answer still
	// comes from the configured response selector.
	structured := e.Spec.Response.Format == "json" || e.Spec.Response.Format == "jsonl"
	progress := e.progress(r.Out)
	out, stderr, err := runCmd(cmd, r.Out, structured, progress)
	if progress != nil {
		progress.flush()
		if progress.failure != "" {
			err = errors.Join(err, errors.New(progress.failure))
		}
	}
	if err != nil {
		if stderr != "" {
			err = fmt.Errorf("%w: %s", err, stderr)
		}
		if progress != nil {
			return progress.lastMessage, fmt.Errorf("%s: %w", e.ID, err)
		}
		return strings.TrimSpace(out), fmt.Errorf("%s: %w", e.ID, err)
	}
	ans, perr := ParseResponse(e.Spec.Response, []byte(out))
	if perr != nil {
		if progress != nil && progress.quietStderr {
			if stderr != "" {
				perr = fmt.Errorf("%w: %s", perr, stderr)
			}
			return progress.lastMessage, fmt.Errorf("%s: %w", e.ID, perr)
		}
		return strings.TrimSpace(out), fmt.Errorf("%s: %w", e.ID, perr)
	}
	if structured && (progress == nil || progress.lastMessage != ans) {
		tlog.Emit(r.Out, tlog.Entry{Kind: tlog.KindAgent, Text: ans})
	}
	return ans, nil
}

// progress is the live renderer of a structured backend's output, if bc has one.
func (e Exec) progress(out io.Writer) *backendStream {
	if e.Spec.Response.Format != "jsonl" {
		return nil
	}
	switch filepath.Base(e.Spec.Command) {
	case "cmd":
		return &backendStream{out: out, render: (&commandCodeTranscript{}).render}
	case "codex":
		return &backendStream{out: out, render: renderCodex, quietStderr: true}
	}
	return nil
}

// streams reports whether the backend shows progress while it runs (so a
// long silence means it hung).
func (e Exec) streams() bool {
	switch e.Spec.Response.Format {
	case "json":
		return false
	case "jsonl":
		return e.progress(nil) != nil
	}
	return true
}

// runCmd captures stdout and stderr and forwards output for live rendering.
func runCmd(cmd *exec.Cmd, tee io.Writer, quietStdout bool, progress *backendStream) (stdout, stderr string, err error) {
	var out, errb bytes.Buffer
	cmd.Stdout = &out
	if tee != nil && !quietStdout {
		cmd.Stdout = io.MultiWriter(&out, tee)
	}
	cmd.Stderr = &errb
	if tee != nil && progress == nil {
		cmd.Stderr = io.MultiWriter(&errb, tee)
	}
	if progress != nil {
		cmd.Stdout = io.MultiWriter(&out, progress)
		if tee != nil && !progress.quietStderr {
			cmd.Stderr = io.MultiWriter(&errb, backendStderr{stream: progress})
		}
	}
	err = cmd.Run()
	return out.String(), strings.TrimSpace(errb.String()), err
}

// ParseResponse extracts the answer from raw stdout.
func ParseResponse(spec ResponseSpec, raw []byte) (string, error) {
	switch spec.Format {
	case "", "text":
		return strings.TrimSpace(string(raw)), nil
	case "json":
		var v any
		if err := json.Unmarshal(raw, &v); err != nil {
			return "", fmt.Errorf("response is not JSON: %w", err)
		}
		s, ok := pointerString(v, spec.Pointer)
		if !ok {
			return "", fmt.Errorf("response has no %s", spec.Pointer)
		}
		return strings.TrimSpace(s), nil
	case "jsonl":
		var parts []string
		for _, line := range bytes.Split(raw, []byte("\n")) {
			line = bytes.TrimSpace(line)
			if len(line) == 0 {
				continue
			}
			var v any
			if json.Unmarshal(line, &v) != nil {
				continue
			}
			if !matches(v, spec.Match) {
				continue
			}
			if s, ok := pointerString(v, spec.Pointer); ok {
				parts = append(parts, s)
			}
		}
		if len(parts) == 0 {
			return "", errors.New("no matching response line")
		}
		if spec.Take == "concat" {
			return strings.TrimSpace(strings.Join(parts, "")), nil
		}
		return strings.TrimSpace(parts[len(parts)-1]), nil
	}
	return "", fmt.Errorf("unknown response format %q", spec.Format)
}

func matches(v any, m map[string]string) bool {
	for p, want := range m {
		got, ok := pointer(v, p)
		if !ok || fmt.Sprint(got) != want {
			return false
		}
	}
	return true
}

func pointerString(v any, p string) (string, bool) {
	got, ok := pointer(v, p)
	if !ok {
		return "", false
	}
	s, ok := got.(string)
	return s, ok
}

// pointer resolves an RFC 6901 JSON pointer.
func pointer(v any, p string) (any, bool) {
	if p == "" {
		return v, true
	}
	if !strings.HasPrefix(p, "/") {
		return nil, false
	}
	for _, tok := range strings.Split(p[1:], "/") {
		tok = strings.NewReplacer("~1", "/", "~0", "~").Replace(tok)
		switch c := v.(type) {
		case map[string]any:
			x, ok := c[tok]
			if !ok {
				return nil, false
			}
			v = x
		case []any:
			i, err := strconv.Atoi(tok)
			if err != nil || i < 0 || i >= len(c) {
				return nil, false
			}
			v = c[i]
		default:
			return nil, false
		}
	}
	return v, true
}

// Chain tries backends in order until one succeeds.
type Chain []Backend

func (c Chain) Name() string { return c[0].Name() }

func (c Chain) Run(ctx context.Context, r Request) (string, error) {
	var errs []error
	if r.Recorder == nil {
		r.Recorder = &Recorder{}
	}
	brief := r.Brief
	for i, b := range c {
		req := r
		req.Backend = b.Name()
		switch backend := b.(type) {
		case Exec:
			if err := backend.validateEffort(req.Effort); err != nil {
				if i == 0 {
					return "", err
				}
				req.Effort = ""
			}
		case Claude:
			if i > 0 && !slices.Contains(ClaudeEfforts, req.Effort) {
				req.Effort = ""
			}
		}
		out, err := b.Run(ctx, req)
		if err == nil {
			return out, nil
		}
		if u, ok := AsUnavailable(err); ok {
			// "" keeps the old behavior: any failure tries the next backend.
			if r.OnStall == StallAsk || r.OnStall == StallFail || i == len(c)-1 {
				return out, err
			}
			// The next backend takes over what this one did.
			tlog.Emit(r.Out, tlog.Entry{Kind: tlog.KindBC, Text: fmt.Sprintf("%v: sigue %s", err, c[i+1].Name()), Error: true})
			r.Brief = HandoffBrief(Handoff{Brief: brief, From: b.Name(), Reason: u.Error(), Dir: r.Dir}, r.Recorder)
			r.Recorder.Reset()
			errs = append(errs, err)
			continue
		}
		errs = append(errs, err)
		if ctx.Err() != nil {
			break
		}
		tlog.Emit(r.Out, tlog.Entry{Kind: tlog.KindBC, Text: fmt.Sprintf("backend %s falló: %v", b.Name(), err), Error: true})
	}
	return "", errors.Join(errs...)
}

// Registry holds the configured backends. "claude" is always available.
type Registry struct {
	Specs map[string]ExecSpec
}

type backendsFile struct {
	Backends map[string]ExecSpec `yaml:"backends"`
}

// LoadRegistry reads backends files in order; later files replace backends
// with the same name. Missing files are skipped.
func LoadRegistry(paths ...string) (*Registry, error) {
	reg := &Registry{Specs: map[string]ExecSpec{}}
	for _, p := range paths {
		specs, err := LoadFile(p)
		if err != nil {
			return nil, err
		}
		for name, s := range specs {
			reg.Specs[name] = s
		}
	}
	if err := checkFallbacks(reg.Specs); err != nil {
		return nil, err
	}
	return reg, nil
}

// LoadFile reads and validates the backends of one file (none when it is
// missing). Fallbacks are not checked: they may name backends of another file.
func LoadFile(p string) (map[string]ExecSpec, error) {
	specs := map[string]ExecSpec{}
	b, err := os.ReadFile(p)
	if os.IsNotExist(err) {
		return specs, nil
	}
	if err != nil {
		return nil, err
	}
	var f backendsFile
	dec := yaml.NewDecoder(bytes.NewReader(b))
	dec.KnownFields(true)
	if err := dec.Decode(&f); err != nil && !errors.Is(err, io.EOF) {
		return nil, fmt.Errorf("%s: %w", p, err)
	}
	for _, name := range sortedNames(f.Backends) {
		s := f.Backends[name]
		if err := s.Validate(name); err != nil {
			return nil, fmt.Errorf("%s: %w", p, err)
		}
		specs[name] = s
	}
	return specs, nil
}

func sortedNames(m map[string]ExecSpec) []string {
	names := make([]string, 0, len(m))
	for n := range m {
		names = append(names, n)
	}
	sort.Strings(names)
	return names
}

// checkFallbacks reports a fallback that names no backend in specs (claude
// is always there).
func checkFallbacks(specs map[string]ExecSpec) error {
	for _, name := range sortedNames(specs) {
		for _, fb := range specs[name].Fallback {
			if _, ok := specs[fb]; !ok && fb != "claude" {
				return fmt.Errorf("backend %s: unknown fallback %q", name, fb)
			}
		}
	}
	return nil
}

var backendNameRe = regexp.MustCompile(`^[a-z0-9][a-z0-9_-]{0,30}$`)

// ValidName checks a backend name chosen in the dashboard.
func ValidName(name string) error {
	if name == "claude" {
		return errors.New(`"claude" is the built-in backend and cannot be redefined`)
	}
	if !backendNameRe.MatchString(name) {
		return fmt.Errorf("backend name %q: 1-31 lowercase letters, digits, '-' or '_'", name)
	}
	return nil
}

// Names lists every available backend.
func (g *Registry) Names() []string {
	names := []string{"claude"}
	for n := range g.Specs {
		if n != "claude" {
			names = append(names, n)
		}
	}
	sort.Strings(names[1:])
	return names
}

func (g *Registry) single(name string) (Backend, []string, error) {
	if s, ok := g.Specs[name]; ok {
		return Exec{ID: name, Spec: s}, s.Fallback, nil
	}
	if name == "" || name == "claude" {
		return Claude{}, nil, nil
	}
	return nil, nil, fmt.Errorf("unknown backend %q (available: %s)", name, strings.Join(g.Names(), ", "))
}

// Get returns the named backend, wrapped with its fallbacks (one level).
func (g *Registry) Get(name string) (Backend, error) {
	b, fbs, err := g.single(name)
	if err != nil || len(fbs) == 0 {
		return b, err
	}
	chain := Chain{b}
	for _, fb := range fbs {
		x, _, err := g.single(fb)
		if err != nil {
			return nil, err
		}
		chain = append(chain, x)
	}
	return chain, nil
}

// Example is the commented backends.yml written by `bc suggested`.
const Example = `# Backends for bc delegate / workflow checks / plan stages.
# "claude" (claude -p) is built in. Placeholders: {model} {effort} {dir} {prompt}.
# An argument that expands to "" is dropped together with the flag before it.
# For args containing {effort}, optional efforts lists native values and
# default_effort picks one when the caller does not set effort.
backends:
  opencode:
    command: opencode
    # add --variant, "{effort}" if the model supports reasoning variants
    args: [run, --model, "{model}", "{prompt}"]
    edit_args: [--auto]
    input: argument
    model: opencode-go/deepseek-v4-pro
    timeout: 30m
  cmd:
    command: cmd
    args: [-p, --skip-onboarding, --no-session, --output-format, json, --model, "{model}", --effort, "{effort}"]
    edit_args: [--accept-edits]
    run_args: [--yolo]   # print mode blocks shell commands without it
    input: stdin
    timeout: 30m
    response: { format: jsonl, pointer: /finalText, match: { "/type": result } }
  cmd-acp:
    command: cmd
    transport: acp
    args: [acp]
    model: deepseek/deepseek-v4-flash
    acp_policy: auto
    timeout: 30m
#  codex:
#    command: codex
#    args: [exec, --json, --ephemeral, "-"]
#    response:
#      format: jsonl
#      match: { "/type": item.completed, "/item/type": agent_message }
#      pointer: /item/text
#  gemini:
#    command: gemini
#    args: [--output-format, json, --model, "{model}"]
#    response: { format: json, pointer: /response }
#    fallback: [claude]
`

// Presets are ready-made backends offered when adding one in the dashboard
// (the same ones Example shows).
var Presets = map[string]ExecSpec{
	"cmd-acp": {Command: "cmd", Transport: "acp", Args: []string{"acp"},
		Model: "deepseek/deepseek-v4-flash", ACPPolicy: "auto", Timeout: "30m"},
	"opencode": {Command: "opencode", Args: []string{"run", "--model", "{model}", "{prompt}"}, EditArgs: []string{"--auto"},
		Input: "argument", Model: "opencode-go/deepseek-v4-pro", Timeout: "30m"},
	"cmd": {Command: "cmd", Args: []string{"-p", "--skip-onboarding", "--no-session", "--output-format", "json", "--model", "{model}", "--effort", "{effort}"},
		EditArgs: []string{"--accept-edits"}, RunArgs: []string{"--yolo"}, Input: "stdin", Timeout: "30m",
		Response: ResponseSpec{Format: "jsonl", Pointer: "/finalText", Match: map[string]string{"/type": "result"}}},
	"codex": {Command: "codex", Args: []string{"exec", "--json", "--ephemeral", "-"},
		Response: ResponseSpec{Format: "jsonl", Match: map[string]string{"/type": "item.completed", "/item/type": "agent_message"}, Pointer: "/item/text"}},
	"gemini": {Command: "gemini", Args: []string{"--output-format", "json", "--model", "{model}"},
		Response: ResponseSpec{Format: "json", Pointer: "/response"}, Fallback: []string{"claude"}},
}

// ClaudeModels and ClaudeEfforts are what the built-in claude backend offers
// (full model ids are accepted too, they are just not listed).
var (
	ClaudeModels  = []string{"opus", "sonnet", "haiku"}
	ClaudeEfforts = []string{"low", "medium", "high", "xhigh", "max"}
)

// BackendInfo describes what a backend accepts, for pickers.
type BackendInfo struct {
	Name          string   `json:"name"`
	Models        []string `json:"models"`
	DefaultModel  string   `json:"default_model,omitempty"`
	Efforts       []string `json:"efforts"`
	DefaultEffort string   `json:"default_effort,omitempty"`
}

// Info is the picker description of an exec backend: the model aliases plus
// the default model (deduped, sorted), and efforts only when args use {effort}.
func (s ExecSpec) Info(name string) BackendInfo {
	seen := map[string]bool{}
	models := []string{}
	for k := range s.Models {
		if !seen[k] {
			seen[k] = true
			models = append(models, k)
		}
	}
	sort.Strings(models)
	if s.Model != "" && !seen[s.Model] {
		models = append([]string{s.Model}, models...)
	}
	efforts := []string{}
	if s.usesEffort() {
		efforts = append(efforts, s.Efforts...)
		if len(s.Efforts) == 0 {
			efforts = append(efforts, ClaudeEfforts...)
		}
	}
	return BackendInfo{Name: name, Models: models, DefaultModel: s.Model, Efforts: efforts, DefaultEffort: s.DefaultEffort}
}

// Infos describes every available backend, claude first.
func (g *Registry) Infos() []BackendInfo {
	out := []BackendInfo{}
	for _, n := range g.Names() {
		if s, ok := g.Specs[n]; ok {
			out = append(out, s.Info(n))
		} else {
			out = append(out, BackendInfo{Name: n, Models: append([]string{}, ClaudeModels...), Efforts: append([]string{}, ClaudeEfforts...)})
		}
	}
	return out
}

// Package plan runs multi-stage plans: stages with dependencies, each in its
// own git worktree and branch, executed as interactive Claude sessions or
// headless agents, with review/tests per stage or at checkpoints.
package plan

import (
	"bytes"
	"errors"
	"fmt"
	"io"
	"os"
	"path/filepath"
	"regexp"
	"strings"
	"text/tabwriter"

	"gopkg.in/yaml.v3"

	"github.com/tomasweigenast/better-code/internal/workflow"
)

const (
	ExecSession  = "session"  // interactive claude PTY (attachable)
	ExecHeadless = "headless" // backend run (claude -p, opencode, cmd...)

	KindTask       = "task"
	KindCheckpoint = "checkpoint" // only runs checks over the merge of its deps
)

// Opts are the per-stage settings; Defaults fills the unset ones.
type Opts struct {
	Executor string    `yaml:"executor,omitempty" json:"executor,omitempty"`
	Backend  string    `yaml:"backend,omitempty" json:"backend,omitempty"`
	Model    string    `yaml:"model,omitempty" json:"model,omitempty"`
	Effort   string    `yaml:"effort,omitempty" json:"effort,omitempty"`
	Checks   *[]string `yaml:"checks,omitempty" json:"checks,omitempty"` // review, tests ([] = none)
	// Steps run after each turn: groups in series, the steps of a group in
	// parallel; presets (review, tests) or custom agents. Replaces Checks.
	Steps     *[]workflow.Group `yaml:"steps,omitempty" json:"steps,omitempty"`
	OnDone    string            `yaml:"on_done,omitempty" json:"on_done,omitempty"`       // auto | ask
	MaxRounds *int              `yaml:"max_rounds,omitempty" json:"max_rounds,omitempty"` // fix rounds per check
	// PermissionMode is passed to session stages (claude --permission-mode).
	PermissionMode string `yaml:"permission_mode,omitempty" json:"permission_mode,omitempty"`
	// Compact sends /compact to a session stage while its steps run (by
	// threshold or always); unset uses the project's setting.
	Compact *workflow.Compact `yaml:"compact,omitempty" json:"compact,omitempty"`
	// TestsBy says who writes the tests when the stage has a tests step:
	// check (default: only the tests check) or implementer (the stage agent
	// writes them and the check audits).
	TestsBy string `yaml:"tests_by,omitempty" json:"tests_by,omitempty"`
}

// Who writes the tests of a stage with a tests step.
const (
	TestsByCheck       = "check"
	TestsByImplementer = "implementer"
)

// hasTestsStep reports whether any step is the tests check.
func hasTestsStep(groups []workflow.Group) bool {
	for _, g := range groups {
		for _, st := range g {
			if st.Role == workflow.StepTests {
				return true
			}
		}
	}
	return false
}

// Stage is one unit of work.
type Stage struct {
	ID         string   `yaml:"id" json:"id"`
	Title      string   `yaml:"title,omitempty" json:"title,omitempty"`
	Kind       string   `yaml:"kind,omitempty" json:"kind,omitempty"`
	Prompt     string   `yaml:"prompt,omitempty" json:"prompt,omitempty"`
	PromptFile string   `yaml:"prompt_file,omitempty" json:"prompt_file,omitempty"`
	DependsOn  []string `yaml:"depends_on,omitempty" json:"depends_on,omitempty"`
	// Commit, when it has a message, is committed by bc after approval
	// (otherwise the stage agent is asked to commit).
	Commit *CommitSpec `yaml:"commit,omitempty" json:"commit,omitempty"`
	Opts   `yaml:",inline"`
}

// CommitSpec is the commit a stage proposes: message and, optionally, the
// files to add (paths relative to the repo; empty adds every change).
type CommitSpec struct {
	Message string   `yaml:"message,omitempty" json:"message,omitempty"`
	Files   []string `yaml:"files,omitempty" json:"files,omitempty"`
}

// MergeOpts configures the final merge done by the main session.
type MergeOpts struct {
	Order        []string `yaml:"order,omitempty" json:"order,omitempty"`
	Instructions string   `yaml:"instructions,omitempty" json:"instructions,omitempty"`
	// Branch is where the stages are merged when the plan opens a PR
	// (default plan/<id>); PRBase is the PR's base branch (default: the
	// branch checked out when the plan finished).
	Branch string `yaml:"branch,omitempty" json:"branch,omitempty"`
	PRBase string `yaml:"pr_base,omitempty" json:"pr_base,omitempty"`
}

// Finish steps: what happens once every stage is done. commit runs inside
// each stage (after approval); the rest are handed to the main session.
const (
	FinishCommit = "commit"
	FinishMerge  = "merge"
	FinishTests  = "tests"
	FinishPush   = "push"
	FinishPR     = "pr"
	FinishClean  = "clean"
)

// FinishOrder is every finish step in the order they run.
var FinishOrder = []string{FinishCommit, FinishMerge, FinishTests, FinishPush, FinishPR, FinishClean}

// DefaultFinish is used when a plan sets no finish steps.
var DefaultFinish = []string{FinishCommit, FinishMerge, FinishTests, FinishClean}

// Plan is a plan.yml.
type Plan struct {
	Name        string                        `yaml:"name" json:"name"`
	Title       string                        `yaml:"title,omitempty" json:"title,omitempty"`             // short human name
	Description string                        `yaml:"description,omitempty" json:"description,omitempty"` // one or two lines
	Base        string                        `yaml:"base,omitempty" json:"base,omitempty"`               // git ref; default HEAD
	MaxParallel int                           `yaml:"max_parallel,omitempty" json:"max_parallel,omitempty"`
	Defaults    Opts                          `yaml:"defaults,omitempty" json:"defaults,omitempty"`
	CheckAgents map[string]workflow.AgentSpec `yaml:"check_agents,omitempty" json:"check_agents,omitempty"`
	// ConflictAgent resolves conflicts when merging a stage's dependencies.
	ConflictAgent workflow.AgentSpec `yaml:"conflict_agent,omitempty" json:"conflict_agent,omitempty"`
	Stages        []Stage            `yaml:"stages" json:"stages"`
	Merge         MergeOpts          `yaml:"merge,omitempty" json:"merge,omitempty"`
	// Finish lists the steps once every stage is done (FinishOrder); nil
	// uses DefaultFinish, [] does nothing.
	Finish *[]string `yaml:"finish,omitempty" json:"finish,omitempty"`
}

// FinishSteps returns the plan's finish steps in run order (pr implies push).
func (p *Plan) FinishSteps() []string {
	set := map[string]bool{}
	src := DefaultFinish
	if p.Finish != nil {
		src = *p.Finish
	}
	for _, f := range src {
		set[f] = true
	}
	if set[FinishPR] {
		set[FinishPush] = true
	}
	var out []string
	for _, f := range FinishOrder {
		if set[f] {
			out = append(out, f)
		}
	}
	return out
}

// Has reports whether the plan runs finish step f.
func (p *Plan) Has(f string) bool {
	for _, x := range p.FinishSteps() {
		if x == f {
			return true
		}
	}
	return false
}

func (p *Plan) validateFinish() error {
	if p.Finish == nil {
		return nil
	}
	known := map[string]bool{}
	for _, f := range FinishOrder {
		known[f] = true
	}
	seen := map[string]bool{}
	for _, f := range *p.Finish {
		if !known[f] {
			return fmt.Errorf("finish: unknown step %q (%s)", f, strings.Join(FinishOrder, ", "))
		}
		if seen[f] {
			return fmt.Errorf("finish: duplicate step %q", f)
		}
		seen[f] = true
	}
	if !p.Has(FinishCommit) {
		for _, f := range []string{FinishMerge, FinishPush, FinishPR} {
			if p.Has(f) {
				return fmt.Errorf("finish: %s needs commit", f)
			}
		}
		for _, s := range p.Stages {
			if len(s.DependsOn) > 0 {
				return fmt.Errorf("finish: without commit stage %s cannot depend on others (it would not see their changes)", s.ID)
			}
		}
	}
	for _, f := range []string{FinishPush, FinishPR} {
		if p.Has(f) && !p.Has(FinishMerge) {
			return fmt.Errorf("finish: %s needs merge", f)
		}
	}
	if p.Merge.Branch != "" && !validBranch(p.Merge.Branch) {
		return fmt.Errorf("merge.branch %q is not a valid branch name", p.Merge.Branch)
	}
	if p.Merge.PRBase != "" && !validBranch(p.Merge.PRBase) {
		return fmt.Errorf("merge.pr_base %q is not a valid branch name", p.Merge.PRBase)
	}
	return nil
}

var branchRe = regexp.MustCompile(`^[A-Za-z0-9][A-Za-z0-9._/-]*$`)

func validBranch(b string) bool {
	return branchRe.MatchString(b) && !strings.Contains(b, "..") && !strings.HasSuffix(b, "/") && !strings.HasSuffix(b, ".lock")
}

// DefaultPermissionMode is passed to session stages that set none.
const DefaultPermissionMode = "auto"

// DefaultMaxParallel is used when max_parallel is not set.
const DefaultMaxParallel = 3

// Parse decodes a plan.yml (unknown keys are errors).
func Parse(b []byte) (*Plan, error) {
	var p Plan
	dec := yaml.NewDecoder(bytes.NewReader(b))
	dec.KnownFields(true)
	if err := dec.Decode(&p); err != nil && !errors.Is(err, io.EOF) {
		return nil, fmt.Errorf("plan: %w", err)
	}
	return &p, nil
}

// Load reads a plan file and inlines every prompt_file (relative to the plan
// file's directory), so the plan is self-contained.
func Load(path string) (*Plan, error) {
	b, err := os.ReadFile(path)
	if err != nil {
		return nil, err
	}
	p, err := Parse(b)
	if err != nil {
		return nil, err
	}
	dir := filepath.Dir(path)
	for i := range p.Stages {
		s := &p.Stages[i]
		if s.PromptFile == "" {
			continue
		}
		f := s.PromptFile
		if !filepath.IsAbs(f) {
			f = filepath.Join(dir, f)
		}
		pb, err := os.ReadFile(f)
		if err != nil {
			return nil, fmt.Errorf("stage %s: %w", s.ID, err)
		}
		if s.Prompt != "" {
			s.Prompt += "\n\n"
		}
		s.Prompt += string(pb)
	}
	return p, p.Validate()
}

var idRe = regexp.MustCompile(`^[A-Za-z0-9][A-Za-z0-9._-]*$`)

// ValidID reports whether s is usable as a plan or stage id.
func ValidID(s string) bool { return validID(s) }

func validID(s string) bool {
	return idRe.MatchString(s) && !strings.Contains(s, "..") && !strings.HasSuffix(s, ".") && !strings.HasSuffix(s, ".lock")
}

func validChecks(cs *[]string) error {
	if cs == nil {
		return nil
	}
	for _, c := range *cs {
		if c != "review" && c != "tests" {
			return fmt.Errorf("unknown check %q (review, tests)", c)
		}
	}
	return nil
}

func (o Opts) validate() error {
	switch o.Executor {
	case "", ExecSession, ExecHeadless:
	default:
		return fmt.Errorf("executor %q (session, headless)", o.Executor)
	}
	switch o.OnDone {
	case "", workflow.OnDoneAsk, workflow.OnDoneAuto:
	default:
		return fmt.Errorf("on_done %q (auto, ask)", o.OnDone)
	}
	switch o.PermissionMode {
	case "", "auto", "acceptEdits", "bypassPermissions", "dontAsk", "manual", "default", "plan":
	default:
		return fmt.Errorf("permission_mode %q (auto, acceptEdits, bypassPermissions, dontAsk, manual)", o.PermissionMode)
	}
	switch o.TestsBy {
	case "", TestsByCheck, TestsByImplementer:
	default:
		return fmt.Errorf("tests_by %q (check, implementer)", o.TestsBy)
	}
	if o.MaxRounds != nil && *o.MaxRounds < 0 {
		return fmt.Errorf("max_rounds must be >= 0")
	}
	if o.Compact != nil && (o.Compact.Threshold < 0 || o.Compact.Threshold > 100) {
		return fmt.Errorf("compact.threshold must be between 0 and 100")
	}
	if o.Executor == ExecSession && o.Backend != "" && o.Backend != "claude" {
		return fmt.Errorf("executor session only runs claude (backend %q needs executor headless)", o.Backend)
	}
	if o.Steps != nil {
		// Resolved stages list step names in Checks: Steps is the source.
		return workflow.ValidateGroups(workflow.Normalize(*o.Steps))
	}
	return validChecks(o.Checks)
}

func (c *CommitSpec) validate() error {
	if c == nil {
		return nil
	}
	if strings.TrimSpace(c.Message) == "" && len(c.Files) > 0 {
		return fmt.Errorf("files need a message")
	}
	for _, f := range c.Files {
		clean := filepath.ToSlash(filepath.Clean(f))
		if f == "" || filepath.IsAbs(f) || clean == ".." || strings.HasPrefix(clean, "../") {
			return fmt.Errorf("file %q must be a relative path inside the repo", f)
		}
	}
	return nil
}

// Validate checks names, references, cycles and options.
func (p *Plan) Validate() error {
	if !validID(p.Name) {
		return fmt.Errorf("name %q: use letters, digits, '.', '_' or '-'", p.Name)
	}
	if p.MaxParallel < 0 {
		return fmt.Errorf("max_parallel must be >= 0")
	}
	if len(p.Stages) == 0 {
		return fmt.Errorf("plan has no stages")
	}
	if err := p.Defaults.validate(); err != nil {
		return fmt.Errorf("defaults: %w", err)
	}
	for role, spec := range p.CheckAgents {
		if err := spec.ValidateACP(role); err != nil {
			return fmt.Errorf("check_agents.%s: %w", role, err)
		}
		if role != "review" && role != "tests" {
			return fmt.Errorf("check_agents: unknown role %q (review, tests)", role)
		}
	}
	seen := map[string]bool{}
	for _, s := range p.Stages {
		if !validID(s.ID) {
			return fmt.Errorf("stage id %q: use letters, digits, '.', '_' or '-'", s.ID)
		}
		if seen[s.ID] {
			return fmt.Errorf("duplicate stage id %q", s.ID)
		}
		seen[s.ID] = true
	}
	for _, s := range p.Stages {
		r := p.Resolve(s)
		if err := s.Opts.validate(); err != nil {
			return fmt.Errorf("stage %s: %w", s.ID, err)
		}
		if err := r.Opts.validate(); err != nil {
			return fmt.Errorf("stage %s: %w", s.ID, err)
		}
		if err := s.Commit.validate(); err != nil {
			return fmt.Errorf("stage %s: commit: %w", s.ID, err)
		}
		for _, d := range s.DependsOn {
			if !seen[d] {
				return fmt.Errorf("stage %s: unknown dependency %q", s.ID, d)
			}
			if d == s.ID {
				return fmt.Errorf("stage %s depends on itself", s.ID)
			}
		}
		switch r.Kind {
		case KindTask:
			if strings.TrimSpace(s.Prompt) == "" && s.PromptFile == "" {
				return fmt.Errorf("stage %s: prompt or prompt_file is required", s.ID)
			}
		case KindCheckpoint:
			if len(s.DependsOn) == 0 {
				return fmt.Errorf("checkpoint %s needs depends_on", s.ID)
			}
			if len(*r.Steps) == 0 {
				return fmt.Errorf("checkpoint %s needs checks", s.ID)
			}
		default:
			return fmt.Errorf("stage %s: kind %q (task, checkpoint)", s.ID, s.Kind)
		}
	}
	if _, err := p.Waves(); err != nil {
		return err
	}
	for _, id := range p.Merge.Order {
		if !seen[id] {
			return fmt.Errorf("merge.order: unknown stage %q", id)
		}
	}
	return p.validateFinish()
}

// StepGroups returns the stage pipeline before agent defaults are applied.
func (p *Plan) StepGroups(s Stage) []workflow.Group {
	switch {
	case s.Steps != nil:
		return workflow.Normalize(*s.Steps)
	case s.Checks != nil:
		return workflow.GroupsFrom(*s.Checks, nil)
	case p.Defaults.Steps != nil:
		return workflow.Normalize(*p.Defaults.Steps)
	case p.Defaults.Checks != nil:
		return workflow.GroupsFrom(*p.Defaults.Checks, nil)
	default:
		return workflow.GroupsFrom([]string{workflow.StepReview, workflow.StepTests}, nil)
	}
}

// Resolve returns s with the plan defaults applied.
func (p *Plan) Resolve(s Stage) Stage {
	d := p.Defaults
	pick := func(v, def, fallback string) string {
		if v != "" {
			return v
		}
		if def != "" {
			return def
		}
		return fallback
	}
	if s.Kind == "" {
		s.Kind = KindTask
	}
	s.Executor = pick(s.Executor, d.Executor, ExecSession)
	if s.Executor == ExecSession {
		s.Backend = pick(s.Backend, "", "claude")
	} else {
		s.Backend = pick(s.Backend, d.Backend, "claude")
	}
	// Default model/effort only apply to stages on the default backend: a
	// claude alias like "sonnet" means nothing to opencode.
	if s.Backend == pick(d.Backend, "", "claude") {
		s.Model = pick(s.Model, d.Model, "")
		s.Effort = pick(s.Effort, d.Effort, "")
	}
	s.OnDone = pick(s.OnDone, d.OnDone, workflow.OnDoneAuto)
	// Stages run unattended: auto lets Claude's classifier approve safe tool
	// calls instead of blocking on a permission prompt nobody sees.
	s.PermissionMode = pick(s.PermissionMode, d.PermissionMode, DefaultPermissionMode)
	s.TestsBy = pick(s.TestsBy, d.TestsBy, TestsByCheck)
	groups := p.StepGroups(s)
	checks := []string{}
	for gi, g := range groups {
		g = append(workflow.Group(nil), g...)
		for i, st := range g {
			if st.Role != workflow.StepCustom {
				spec, defaults := st.AgentSpec, p.CheckAgents[st.Role]
				policy := pick(spec.ACPPolicy, defaults.ACPPolicy, "")
				if !spec.HasAgentOverride() {
					spec = defaults
				}
				spec.ACPPolicy = policy
				g[i].AgentSpec = spec
			}
			checks = append(checks, st.Name)
		}
		groups[gi] = g
	}
	s.Steps, s.Checks = &groups, &checks
	if s.MaxRounds == nil {
		s.MaxRounds = d.MaxRounds
	}
	if s.Compact == nil {
		s.Compact = d.Compact
	}
	if s.MaxRounds == nil {
		n := 2
		s.MaxRounds = &n
	}
	return s
}

// Stage returns the resolved stage with the given id.
func (p *Plan) Stage(id string) (Stage, bool) {
	for _, s := range p.Stages {
		if s.ID == id {
			return p.Resolve(s), true
		}
	}
	return Stage{}, false
}

// Waves groups stage ids by dependency depth (wave 1 has no dependencies).
// It fails on cycles.
func (p *Plan) Waves() ([][]string, error) {
	level := map[string]int{}
	deps := map[string][]string{}
	for _, s := range p.Stages {
		deps[s.ID] = s.DependsOn
	}
	const visiting = -1
	var visit func(id string, path []string) (int, error)
	visit = func(id string, path []string) (int, error) {
		switch l := level[id]; {
		case l == visiting:
			return 0, fmt.Errorf("dependency cycle: %s", strings.Join(append(path, id), " → "))
		case l > 0:
			return l, nil
		}
		level[id] = visiting
		max := 0
		for _, d := range deps[id] {
			l, err := visit(d, append(path, id))
			if err != nil {
				return 0, err
			}
			if l > max {
				max = l
			}
		}
		level[id] = max + 1
		return max + 1, nil
	}
	var waves [][]string
	for _, s := range p.Stages {
		l, err := visit(s.ID, nil)
		if err != nil {
			return nil, err
		}
		for len(waves) < l {
			waves = append(waves, nil)
		}
		waves[l-1] = append(waves[l-1], s.ID)
	}
	return waves, nil
}

// MergeOrder is merge.order followed by any remaining stages in wave order.
func (p *Plan) MergeOrder() []string {
	out := append([]string(nil), p.Merge.Order...)
	in := map[string]bool{}
	for _, id := range out {
		in[id] = true
	}
	waves, _ := p.Waves()
	for _, w := range waves {
		for _, id := range w {
			if !in[id] {
				out = append(out, id)
			}
		}
	}
	return out
}

// Parallel returns max_parallel or the default.
func (p *Plan) Parallel() int {
	if p.MaxParallel > 0 {
		return p.MaxParallel
	}
	return DefaultMaxParallel
}

// Table renders the resolved plan by wave (for `bc plan validate`).
func (p *Plan) Table() string {
	waves, _ := p.Waves()
	var sb strings.Builder
	w := tabwriter.NewWriter(&sb, 0, 4, 2, ' ', 0)
	fmt.Fprintln(w, "STAGE\tWAVE\tDEPENDS\tEXEC\tAGENT\tCHECKS\tON_DONE\tTITLE")
	for i, wave := range waves {
		for _, id := range wave {
			st, _ := p.Stage(id)
			exec := st.Executor
			if st.Kind == KindCheckpoint {
				exec = "checkpoint"
			}
			fmt.Fprintf(w, "%s\t%d\t%s\t%s\t%s\t%s\t%s\t%s\n", id, i+1, dash(strings.Join(st.DependsOn, ",")), exec,
				agentLabel(st), dash(strings.Join(*st.Checks, "+")), st.OnDone, st.Title)
		}
	}
	w.Flush()
	sb.WriteString("\n")
	for i, wave := range waves {
		fmt.Fprintf(&sb, "Wave %d: %s\n", i+1, strings.Join(wave, " ║ "))
	}
	fmt.Fprintf(&sb, "Merge: %s\n", strings.Join(p.MergeOrder(), " → "))
	fmt.Fprintf(&sb, "Finish: %s\n", dash(strings.Join(p.FinishSteps(), " → ")))
	if len(p.CheckAgents) > 0 {
		for _, role := range []string{"review", "tests"} {
			if a, ok := p.CheckAgents[role]; ok {
				fmt.Fprintf(&sb, "%s: %s\n", role, agentLabel(Stage{Opts: Opts{Backend: firstNonEmpty(a.Backend, "claude"), Model: a.Model, Effort: a.Effort}}))
			}
		}
	}
	return sb.String()
}

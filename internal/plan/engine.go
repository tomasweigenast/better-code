package plan

import (
	"context"
	"crypto/rand"
	"encoding/hex"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"log/slog"
	"os"
	"path/filepath"
	"sort"
	"strings"
	"sync"
	"text/tabwriter"
	"time"

	"gopkg.in/yaml.v3"

	"github.com/tomasweigenast/better-code/internal/agent"
	"github.com/tomasweigenast/better-code/internal/ask"
	"github.com/tomasweigenast/better-code/internal/events"
	"github.com/tomasweigenast/better-code/internal/prompts"
	"github.com/tomasweigenast/better-code/internal/tlog"
	"github.com/tomasweigenast/better-code/internal/workflow"
)

// Event names published on the bus.
const (
	EventName   = "bc.plan"        // stage state changes (logged)
	OutputEvent = "bc.plan.output" // live stage output chunks (not logged)
)

// Notice is the payload of EventName / OutputEvent events.
type Notice struct {
	Plan   string `json:"plan"`
	Stage  string `json:"stage,omitempty"`
	Status Status `json:"status,omitempty"`
	Phase  string `json:"phase,omitempty"`
	Text   string `json:"text,omitempty"`
	Data   string `json:"data,omitempty"` // OutputEvent only
	// Echo marks a copy of a bc.workflow notice (channels already showed it).
	Echo bool `json:"echo,omitempty"`
}

// SessionOpts configures a session stage's claude process.
type SessionOpts struct {
	Model, Effort, PermissionMode string
	// ClaudeID pins claude's session id (--session-id), or with Resume
	// continues that conversation (--resume).
	ClaudeID string
	Resume   bool
	Name     string // claude --name
	Prompt   string // first message, sent by claude itself once it boots
}

// Host is what the engine needs from the daemon.
type Host interface {
	Publish(e events.Event)   // logged and broadcast
	Broadcast(e events.Event) // broadcast only
	Subscribe() (<-chan events.Event, func())
	StartSession(dir string, o SessionOpts, out io.Writer) (id string, done <-chan struct{}, err error)
	Send(id, text string, enter bool) error
	Kill(id string) error
}

// Workflow is the part of workflow.Engine used for session stages.
type Workflow interface {
	ArmWith(id, dir, project string, cfg workflow.Config, out io.Writer, onDone func(error), commit workflow.CommitHook, checkpoint func(workflow.Progress)) error
	Resume(id, prompt, continuation string, progress workflow.Progress) error
	State(id string) workflow.State
	Approve(id string) error
	Reject(id, feedback string) error
	Disarm(id string)
}

type decision struct {
	approve  bool
	feedback string
	checkID  string
}

type stageRun struct {
	plan         *State
	stage        string
	session      string
	headless     bool
	cancel       context.CancelFunc
	booted       chan struct{}
	boot         *sync.Once
	decide       chan decision // headless approvals
	decisionSent bool
	// attempt cancels the current attempt only (a restart with another agent).
	attempt context.CancelCauseFunc
	// handoff is why the previous attempt stopped, for the next one's prompt.
	handoff string
}

// restartCause stops a stage attempt so it runs again with other options.
type restartCause struct{ reason string }

func (c *restartCause) Error() string { return "restart: " + c.reason }

// Engine schedules and runs plans.
type Engine struct {
	host     Host
	wf       Workflow
	delegate workflow.DelegateFunc
	store    workflow.Store
	log      *slog.Logger

	// BootTimeout is how long to wait for a session stage's SessionStart
	// before telling the user it may be stuck (e.g. trust dialog).
	BootTimeout time.Duration

	// HandoffModel is the model of the session bc opens for the finish steps
	// when the plan has no live main session (HandoffOff: open none). Nil or
	// "" uses DefaultHandoffModel.
	HandoffModel func() string
	handoffMu    sync.Mutex // one handoff at a time: plans of a project share the session

	// Questions holds what stage agents ask the user with `bc ask`.
	Questions *ask.Registry

	mu        sync.Mutex
	plans     map[string]*State
	runs      map[string]*stageRun // plan/stage
	bySession map[string]*stageRun
	ctx       context.Context
}

func NewEngine(host Host, wf Workflow, delegate workflow.DelegateFunc, store workflow.Store, log *slog.Logger) *Engine {
	e := &Engine{host: host, wf: wf, delegate: delegate, store: store, log: log,
		BootTimeout: 45 * time.Second, Questions: ask.New(),
		plans: map[string]*State{}, runs: map[string]*stageRun{}, bySession: map[string]*stageRun{},
		ctx: context.Background()}
	e.Questions.OnChange = e.QuestionChanged
	return e
}

func key(plan, stage string) string { return plan + "/" + stage }

// PlansDir is where the project's plans are stored.
func (e *Engine) PlansDir(project string) string {
	return filepath.Join(e.store.ProjectDir(project), "plans")
}

// SourceDir is where a plan's sources (plan.yml, README.md, prompt files) are
// written before submitting. It lives next to the plan's state, outside the repo.
func SourceDir(store workflow.Store, project, name string) string {
	return filepath.Join(store.ProjectDir(project), "plans", name, "src")
}

// SourceDir is the sources directory of a plan of the project.
func (e *Engine) SourceDir(project, name string) string {
	return SourceDir(e.store, project, name)
}

// physicalPath is the absolute path with symlinks resolved (the path as is
// when it does not exist).
func physicalPath(p string) string {
	abs, err := filepath.Abs(p)
	if err != nil {
		return p
	}
	if r, err := filepath.EvalSymlinks(abs); err == nil {
		return r
	}
	return abs
}

func (e *Engine) worktree(p *State, stage string) string {
	return filepath.Join(e.store.ProjectDir(p.Project), "worktrees", p.ID, stage)
}

// StageFromDir finds the plan and stage whose worktree holds dir (the layout
// of worktree: <home>/projects/<project>/worktrees/<plan>/<stage>), without
// asking the daemon.
func StageFromDir(home, dir string) (planID, stage string, ok bool) {
	clean := func(p string) string {
		if r, err := filepath.EvalSymlinks(p); err == nil {
			return r
		}
		return filepath.Clean(p)
	}
	rel, err := filepath.Rel(clean(filepath.Join(home, "projects")), clean(dir))
	if err != nil {
		return "", "", false
	}
	parts := strings.Split(rel, string(filepath.Separator))
	if len(parts) < 4 || parts[0] == ".." || parts[1] != "worktrees" {
		return "", "", false
	}
	return parts[2], parts[3], true
}

// EntriesPath is the structured transcript of a stage (tlog JSON lines).
func EntriesPath(s *State, stage string) string {
	return filepath.Join(s.Dir(), "stages", stage, "output.jsonl")
}

// LogPath is the output log of a stage.
func LogPath(s *State, stage string) string {
	return filepath.Join(s.Dir(), "stages", stage, "output.log")
}

// Load reads every persisted plan. Stages that were running are marked
// interrupted and plans are left stopped until retried or started.
func (e *Engine) Load() error {
	paths, _ := filepath.Glob(filepath.Join(e.store.Home, "projects", "*", "plans", "*", "state.json"))
	e.mu.Lock()
	defer e.mu.Unlock()
	for _, p := range paths {
		s, err := LoadState(p)
		if err != nil {
			e.log.Warn("plan", "load", p, "err", err)
			continue
		}
		s.Interrupt()
		s.Started = false
		_ = s.Save()
		e.plans[s.ID] = s
	}
	return nil
}

// Run consumes bus events until ctx is done.
func (e *Engine) Run(ctx context.Context) {
	e.mu.Lock()
	e.ctx = ctx
	e.mu.Unlock()
	ch, cancel := e.host.Subscribe()
	defer cancel()
	for {
		select {
		case <-ctx.Done():
			return
		case ev, ok := <-ch:
			if !ok {
				return
			}
			e.handle(ev)
		}
	}
}

func (e *Engine) handle(ev events.Event) {
	if ev.Name == "Stop" {
		e.MainStopped(ev.SessionID)
		e.closeHandoff(ev.SessionID)
	}
	e.mu.Lock()
	r := e.bySession[ev.SessionID]
	if r != nil && ev.Name == "SessionStart" && !r.headless {
		if id := ev.Field("session_id"); id != "" {
			r.plan.Stages[r.stage].ClaudeID = id
			_ = r.plan.Save()
		}
		r.boot.Do(func() { close(r.booted) })
	}
	e.mu.Unlock()
	if r == nil {
		return
	}
	if ev.Name == workflow.EventName {
		var n workflow.Notice
		if json.Unmarshal(ev.Payload, &n) == nil && n.Text != "" {
			e.emit(r.plan, r.stage, strings.TrimPrefix(n.Text, fmt.Sprintf("[%s/%s] ", r.plan.ID, r.stage)), true)
		}
	}
}

// Submit registers a validated plan. With start it begins scheduling.
func (e *Engine) Submit(project string, p *Plan, mainSession string, start bool) (*State, error) {
	if err := p.Validate(); err != nil {
		return nil, err
	}
	base, err := RevParse(project, p.Base)
	if err != nil {
		return nil, fmt.Errorf("base: %w", err)
	}
	e.mu.Lock()
	id := p.Name
	// Re-submitting a plan that has not started yet replaces it (the planner
	// submits as soon as it writes the plan, then may revise it).
	if old, ok := e.plans[id]; ok && old.Project == project && !old.Started {
		s := NewState(id, project, base, p)
		// Revised from outside a session: keep the one it already had.
		s.MainSession = firstNonEmpty(mainSession, old.MainSession)
		s.Created = old.Created
		s.path = old.path
		e.plans[id] = s
		e.mu.Unlock()
		return e.finishSubmit(s, p, start, "actualizado")
	}
	for i := 2; ; i++ {
		_, taken := e.plans[id]
		if _, err := os.Stat(filepath.Join(e.PlansDir(project), id, "state.json")); !taken && os.IsNotExist(err) && !branchExists(project, BranchName(id, p.Stages[0].ID)) {
			break
		}
		id = fmt.Sprintf("%s-%d", p.Name, i)
	}
	s := NewState(id, project, base, p)
	s.MainSession = mainSession
	dir := filepath.Join(e.PlansDir(project), id)
	s.path = filepath.Join(dir, "state.json")
	e.plans[id] = s
	e.mu.Unlock()
	if err := os.MkdirAll(dir, 0o700); err != nil {
		return nil, err
	}
	return e.finishSubmit(s, p, start, "enviado")
}

func (e *Engine) finishSubmit(s *State, p *Plan, start bool, verb string) (*State, error) {
	if b, err := yaml.Marshal(p); err == nil {
		_ = os.WriteFile(filepath.Join(filepath.Dir(s.path), "plan.yml"), b, 0o600)
	}
	if err := e.save(s); err != nil {
		return nil, err
	}
	e.publish(s, "", fmt.Sprintf("📋 plan %s %s: %d etapas", s.ID, verb, len(p.Stages)))
	if start {
		return s, e.Start(s.ID)
	}
	return s, nil
}

func (e *Engine) save(s *State) error {
	e.mu.Lock()
	defer e.mu.Unlock()
	return s.Save()
}

func (e *Engine) get(id string) (*State, error) {
	e.mu.Lock()
	defer e.mu.Unlock()
	s, ok := e.plans[id]
	if !ok {
		return nil, fmt.Errorf("no plan %q", id)
	}
	return s, nil
}

// Get returns a plan state.
func (e *Engine) Get(id string) (*State, error) { return e.get(id) }

// StageAgent is "backend/model" of a plan stage's own agent (the
// implementer), "" if the plan or stage is unknown.
func (e *Engine) StageAgent(planID, stage string) string {
	e.mu.Lock()
	defer e.mu.Unlock()
	s := e.plans[planID]
	if s == nil {
		return ""
	}
	st, ok := s.Plan.Stage(stage)
	if !ok {
		return ""
	}
	if st.Model == "" {
		return st.Backend
	}
	return st.Backend + "/" + st.Model
}

// Start begins (or resumes) scheduling a plan.
func (e *Engine) Start(id string) error {
	s, err := e.get(id)
	if err != nil {
		return err
	}
	e.mu.Lock()
	s.Started = true
	e.mu.Unlock()
	e.schedule(s)
	return nil
}

// schedule starts every ready stage and, when all are done, hands the merge
// to the main session.
func (e *Engine) schedule(s *State) {
	e.mu.Lock()
	ready := s.Ready()
	var runs []*stageRun
	for _, id := range ready {
		s.Begin(id)
		ctx, cancel := context.WithCancel(e.ctx)
		r := &stageRun{plan: s, stage: id, cancel: cancel, booted: make(chan struct{}), boot: &sync.Once{}, decide: make(chan decision, 1)}
		e.runs[key(s.ID, id)] = r
		runs = append(runs, r)
		st, _ := s.Plan.Stage(id)
		go e.runStage(ctx, r, st)
	}
	complete := s.Complete() && !s.MergeSent
	idle := len(ready) == 0 && s.Started && s.Idle() && !s.Complete()
	if complete {
		s.MergeSent = true
		s.InitFinish()
		if len(s.Plan.FinishSteps()) == 0 {
			_ = s.SetFinish(StepHandoff, StepSkipped, "el plan no tiene pasos finales")
		}
	}
	summary := s.Summary()
	_ = s.Save()
	e.mu.Unlock()
	for _, r := range runs {
		e.publish(s, r.stage, "▶️ etapa iniciada")
	}
	if complete {
		e.finish(s)
	} else if idle {
		e.publish(s, "", "⏸ plan detenido: "+summary+". Usá bc plan retry "+s.ID+" <etapa>.")
	}
}

func (e *Engine) runStage(ctx context.Context, r *stageRun, st Stage) {
	defer r.cancel()
	s := r.plan
	var err error
	for {
		actx, cancel := context.WithCancelCause(ctx)
		e.mu.Lock()
		r.attempt = cancel
		e.mu.Unlock()
		err = e.execStage(actx, r, st)
		cause := context.Cause(actx)
		cancel(nil)
		var rc *restartCause
		if ctx.Err() != nil || !errors.As(cause, &rc) {
			break
		}
		// Another agent takes over: a new attempt of the same run.
		e.mu.Lock()
		if r.session != "" {
			delete(e.bySession, r.session)
		}
		r.session, r.headless, r.handoff = "", false, rc.reason
		s.Begin(r.stage)
		st, _ = s.Plan.Stage(r.stage)
		_ = s.Save()
		e.mu.Unlock()
		e.publish(s, r.stage, "🔁 la etapa sigue con otro agente ("+agentLabel(st)+"): "+rc.reason)
	}
	if ctx.Err() != nil && err != nil {
		err = errCancelled
	}
	e.mu.Lock()
	project, branch, excl := s.Project, BranchName(s.ID, r.stage), stageExcludes(s, r.stage)
	e.mu.Unlock()
	commits := Commits(project, branch, excl...)
	// Nobody is left to read an answer.
	e.Questions.Cancel(func(q ask.Question) bool { return q.Plan == s.ID && q.Stage == r.stage })
	e.mu.Lock()
	delete(e.runs, key(s.ID, r.stage))
	if r.session != "" {
		delete(e.bySession, r.session)
	}
	if errors.Is(err, errInterrupted) || (err != nil && e.ctx.Err() != nil) {
		ss := s.Stages[r.stage]
		ss.Status, ss.Ended, ss.Error = Interrupted, time.Now(), err.Error()
		s.block(r.stage)
	} else if errors.Is(err, errCancelled) {
		ss := s.Stages[r.stage]
		ss.Status, ss.Ended, ss.Phase = Cancelled, time.Now(), ""
	} else {
		s.Finish(r.stage, err)
	}
	ss := s.Stages[r.stage]
	ss.Commits = commits
	if err == nil {
		ss.Progress, ss.CommitBase = nil, ""
	}
	_ = s.Save()
	status := ss.Status
	e.mu.Unlock()
	switch {
	case err == nil:
		e.publish(s, r.stage, "✅ etapa terminada")
	case status == Interrupted:
		e.publish(s, r.stage, "⏸ etapa interrumpida: "+err.Error())
	case errors.Is(err, errCancelled):
		e.publish(s, r.stage, "⏹ etapa cancelada")
	default:
		e.publish(s, r.stage, "❌ etapa falló: "+err.Error())
	}
	if e.ctx.Err() == nil {
		e.schedule(s)
	}
}

var errInterrupted = errors.New("stage interrupted")
var errCancelled = errors.New("cancelled")

func (e *Engine) setPhase(r *stageRun, phase string) {
	e.mu.Lock()
	r.plan.Stages[r.stage].Phase = phase
	_ = r.plan.Save()
	e.mu.Unlock()
	e.event(r.plan, r.stage, "")
}

func (e *Engine) execStage(ctx context.Context, r *stageRun, st Stage) error {
	s := r.plan
	logPath := LogPath(s, st.ID)
	if err := os.MkdirAll(filepath.Dir(logPath), 0o700); err != nil {
		return err
	}
	f, err := os.OpenFile(logPath, os.O_CREATE|os.O_APPEND|os.O_WRONLY, 0o600)
	if err != nil {
		return err
	}
	defer f.Close()
	jf, err := os.OpenFile(EntriesPath(s, st.ID), os.O_CREATE|os.O_APPEND|os.O_WRONLY, 0o600)
	if err != nil {
		return err
	}
	defer jf.Close()
	out := &logWriter{f: f, jf: jf, e: e, plan: s.ID, stage: st.ID}
	e.mu.Lock()
	attempt := s.Stages[st.ID].Attempts
	e.mu.Unlock()
	tlog.Emit(out, tlog.Entry{Kind: tlog.KindPhase, Text: fmt.Sprintf("%s %s (%s, %s) intento %d", st.ID, st.Title, st.Executor, st.Kind, attempt)})

	e.setPhase(r, "worktree")
	wt := e.worktree(s, st.ID)
	if err := e.prepare(ctx, r, st, wt, out); err != nil {
		return err
	}
	e.mu.Lock()
	s.Stages[st.ID].Worktree = wt
	e.mu.Unlock()
	if st.Kind == KindCheckpoint || st.Executor == ExecHeadless {
		return e.runHeadless(ctx, r, st, wt, out)
	}
	return e.runSession(ctx, r, st, wt, out)
}

// prepare creates the stage worktree: from the plan base, or from the first
// dependency's branch with the other dependencies merged in. Merge conflicts
// are handed to the resolver agent.
func (e *Engine) prepare(ctx context.Context, r *stageRun, st Stage, wt string, out io.Writer) error {
	s := r.plan
	branch := BranchName(s.ID, st.ID)
	base := s.Base
	if len(st.DependsOn) > 0 {
		base = BranchName(s.ID, st.DependsOn[0])
	}
	if err := os.MkdirAll(filepath.Dir(wt), 0o700); err != nil {
		return err
	}
	if err := AddWorktree(s.Project, wt, branch, base); err != nil {
		return err
	}
	// A previous attempt may have stopped mid-merge (cancel, daemon restart).
	AbortMerge(wt)
	for _, d := range st.DependsOn {
		db := BranchName(s.ID, d)
		if IsAncestor(wt, db, "HEAD") {
			continue
		}
		files, err := MergeKeep(wt, db)
		if err != nil {
			return err
		}
		if len(files) == 0 {
			continue
		}
		if err := e.resolveConflict(ctx, r, st, wt, db, files, out); err != nil {
			AbortMerge(wt)
			return err
		}
	}
	return nil
}

// MaxResolveAttempts bounds the resolver runs that end with conflicts left.
const MaxResolveAttempts = 3

// resolveConflict runs the merge role until the merge in progress at wt has no
// conflicts, then commits it. The agent asks the user with `bc ask` when the
// right merge is unclear; bc itself checks whether conflicts remain.
func (e *Engine) resolveConflict(ctx context.Context, r *stageRun, st Stage, wt, branch string, files []string, out io.Writer) error {
	s := r.plan
	remaining := ""
	e.publish(s, st.ID, fmt.Sprintf("🔀 conflicto al mergear %s (%s): lo resuelve un agente", branch, strings.Join(files, ", ")))
	for attempt := 1; ; attempt++ {
		if ctx.Err() != nil {
			return errCancelled
		}
		e.setPhase(r, "merge_conflict")
		tlog.Emit(out, tlog.Entry{Kind: tlog.KindPhase, Text: fmt.Sprintf("conflicto al mergear %s: %s", branch, strings.Join(files, ", "))})
		brief := prompts.Render("plan.merge_conflict", map[string]any{
			"Stage": st.ID, "Branch": branch, "Files": "- " + strings.Join(files, "\n- "), "Prompt": st.Prompt,
			"Remaining": remaining, "Ask": prompts.Render("agent.ask", nil),
		})
		_, err := e.run(ctx, out, workflow.Delegation{Role: "merge", Brief: brief, Dir: wt, Project: s.Project,
			Agent: s.Plan.ConflictAgent, Out: out})
		if ctx.Err() != nil {
			return errCancelled
		}
		if err != nil {
			return fmt.Errorf("resolviendo el conflicto con %s: %w", branch, err)
		}
		left := WithMarkers(wt, files)
		if len(left) == 0 {
			if err := CommitMerge(wt); err != nil {
				return fmt.Errorf("commit del merge de %s: %w", branch, err)
			}
			tlog.Emit(out, tlog.Entry{Kind: tlog.KindBC, Text: fmt.Sprintf("conflicto con %s resuelto", branch)})
			e.publish(s, st.ID, "✅ conflicto con "+branch+" resuelto")
			return nil
		}
		if attempt >= MaxResolveAttempts {
			return fmt.Errorf("quedaron conflictos sin resolver al mergear %s en %s tras %d intentos", branch, strings.Join(left, ", "), attempt)
		}
		remaining = strings.Join(left, ", ")
	}
}

// run delegates d after writing its brief to the stage log, so the log (and
// the dashboard) shows what every headless agent was asked.
func (e *Engine) run(ctx context.Context, out io.Writer, d workflow.Delegation) (string, error) {
	tlog.Emit(out, tlog.Entry{Kind: tlog.KindSent, Role: d.Role, Text: d.Brief})
	return e.delegate(ctx, d)
}

func indent(s string) string {
	return "  │ " + strings.ReplaceAll(strings.TrimRight(s, "\n"), "\n", "\n  │ ")
}

// CheckpointBrief is what a checkpoint stage's checks are asked to verify.
// It carries the prompts of every stage it integrates (transitively), so the
// checks can tell a deviation from the brief.
func CheckpointBrief(s *State, st Stage) string {
	var parts []string
	seen := map[string]bool{}
	var walk func(ids []string)
	walk = func(ids []string) {
		for _, id := range ids {
			if seen[id] {
				continue
			}
			seen[id] = true
			d, ok := s.Plan.Stage(id)
			if !ok {
				continue
			}
			walk(d.DependsOn)
			if d.Kind == KindCheckpoint || strings.TrimSpace(d.Prompt) == "" {
				continue
			}
			p := strings.TrimSpace(d.Prompt)
			if len(p) > 4000 {
				p = p[:4000] + "\n[...]"
			}
			name := d.ID
			if d.Title != "" {
				name += " (" + d.Title + ")"
			}
			parts = append(parts, "### "+name+"\n"+p)
		}
	}
	walk(st.DependsOn)
	title := s.Plan.Title
	if s.Plan.Description != "" {
		title = strings.TrimSpace(title + ": " + s.Plan.Description)
	}
	return prompts.Render("plan.checkpoint", map[string]any{"Stage": st.ID, "Deps": strings.Join(st.DependsOn, ", "), "Base": s.Base,
		"Plan": title, "Stages": strings.Join(parts, "\n\n")})
}

// stagePrompt is what a stage agent receives: its task plus how to ask the
// user (`bc ask`), since nobody watches it.
// With a tests step it also says who writes the tests (tests_by).
func stagePrompt(st Stage) string {
	extra := ""
	if st.Steps != nil && hasTestsStep(*st.Steps) {
		key := "plan.tests_by_check"
		if st.TestsBy == TestsByImplementer {
			key = "plan.tests_by_implementer"
		}
		extra = prompts.Render(key, nil) + "\n\n"
	}
	return st.Prompt + "\n\n---\n" + extra + prompts.Render("agent.notes", nil) + "\n\n" + prompts.Render("agent.ask", nil)
}

// StageAt finds the running stage an asking agent belongs to: by its session
// id, or by its working directory being inside the stage's worktree.
func (e *Engine) StageAt(dir, session string) (planID, stage, project string, ok bool) {
	e.mu.Lock()
	defer e.mu.Unlock()
	if r := e.bySession[session]; session != "" && r != nil {
		return r.plan.ID, r.stage, r.plan.Project, true
	}
	if dir == "" {
		return "", "", "", false
	}
	// The worktree lives under BC_HOME as configured, which may be a symlink
	// (/tmp is /private/tmp on macOS); the caller's directory is the physical
	// path. Compare physical paths on both sides.
	dir = physicalPath(dir)
	for _, r := range e.runs {
		wt := physicalPath(e.worktree(r.plan, r.stage))
		if dir == wt || strings.HasPrefix(dir, wt+string(filepath.Separator)) {
			return r.plan.ID, r.stage, r.plan.Project, true
		}
	}
	return "", "", "", false
}

// QuestionChanged mirrors a stage's pending question into the plan state
// (status, dashboard) and tells the user.
func (e *Engine) QuestionChanged(q ask.Question) {
	if q.Plan == "" {
		return
	}
	e.mu.Lock()
	s := e.plans[q.Plan]
	if s == nil || s.Stages[q.Stage] == nil {
		e.mu.Unlock()
		return
	}
	ss := s.Stages[q.Stage]
	if q.Pending() {
		ss.Question = q.Text
	} else if ss.Question == q.Text {
		ss.Question = ""
	}
	_ = s.Save()
	e.mu.Unlock()
	if q.Pending() {
		e.publish(s, q.Stage, q.Summary("bc answer "+q.ID+" (Telegram: /answer "+q.ID+")"))
	} else {
		e.event(s, q.Stage, "")
	}
}

// Answer replies to a stage's pending question.
func (e *Engine) Answer(planID, stage, text string) error {
	q, ok := e.Questions.Find(func(q ask.Question) bool { return q.Plan == planID && q.Stage == stage })
	if !ok {
		return fmt.Errorf("stage %s/%s has no pending question", planID, stage)
	}
	_, err := e.Questions.Answer(q.ID, text)
	return err
}

// commitStage commits an approved stage. bc commits the planned commit
// (message and files) itself; handled is false when changes remain (or the
// plan has no message): prompt then asks the agent to commit them.
func (e *Engine) commitStage(r *stageRun, st Stage, wt string, out io.Writer) (handled bool, prompt string, err error) {
	head, err := RevParse(wt, "HEAD")
	if err != nil {
		return false, "", err
	}
	e.mu.Lock()
	ss := r.plan.Stages[r.stage]
	base := ss.CommitBase
	if base == "" {
		ss.CommitBase = head
		err = r.plan.Save()
		if err != nil {
			ss.CommitBase = ""
		}
	}
	e.mu.Unlock()
	if err != nil {
		return false, "", err
	}
	committed := ""
	if st.Commit != nil && strings.TrimSpace(st.Commit.Message) != "" {
		if base != "" && base != head && IsAncestor(wt, base, head) {
			committed = st.Commit.Message
		} else {
			ok, err := CommitFiles(wt, st.Commit.Message, st.Commit.Files)
			if err != nil {
				return false, "", err
			}
			if ok {
				committed = st.Commit.Message
				tlog.Emit(out, tlog.Entry{Kind: tlog.KindBC, Text: "commit: " + committed})
			}
		}
	}
	status, err := git(wt, "status", "--porcelain")
	if err != nil {
		return false, "", err
	}
	if status == "" {
		return true, "", nil
	}
	return false, prompts.Render("plan.commit", map[string]any{
		"Stage": st.ID, "Branch": BranchName(r.plan.ID, st.ID), "Committed": committed,
	}), nil
}

// Config builds the workflow config of a stage.
func (e *Engine) Config(s *State, st Stage) workflow.Config {
	proj, _ := e.store.Load(s.Project)
	cfg := workflow.Default()
	cfg.Pipeline = nil
	cfg.Steps = append([]workflow.Group(nil), *st.Steps...)
	cfg.OnDone = st.OnDone
	cfg.AfterApproval = nil
	if s.Plan.Has(FinishCommit) {
		cfg.AfterApproval = []string{"commit"}
	}
	cfg.Hold = proj.Hold
	cfg.Compact = proj.Compact
	if st.Compact != nil {
		cfg.Compact = *st.Compact
	}
	cfg.Limits.MaxReviewRounds = *st.MaxRounds
	cfg.Checks = s.Plan.CheckAgents
	cfg.TestsBy = st.TestsBy
	cfg.CommitPrompt = prompts.Render("plan.commit", map[string]any{"Stage": st.ID, "Branch": BranchName(s.ID, st.ID)})
	return cfg
}

func (e *Engine) checkpoint(r *stageRun, progress workflow.Progress) {
	e.mu.Lock()
	defer e.mu.Unlock()
	if e.runs[key(r.plan.ID, r.stage)] == r {
		ss := r.plan.Stages[r.stage]
		ss.Progress = &progress
		if !r.headless {
			ss.Phase = string(progress.State)
		}
		if err := r.plan.Save(); err != nil {
			e.log.Error("save workflow progress", "plan", r.plan.ID, "stage", r.stage, "err", err)
		}
	}
}

func (e *Engine) recovery(r *stageRun, prompt string) (string, workflow.Progress, string) {
	changes := agent.WorkingChanges(e.worktree(r.plan, r.stage)) // outside e.mu: runs git
	e.mu.Lock()
	defer e.mu.Unlock()
	ss := r.plan.Stages[r.stage]
	progress := workflow.Progress{}
	if ss.Progress != nil {
		progress = *ss.Progress
	}
	if ss.Attempts <= 1 {
		return prompt, progress, ""
	}
	reason := r.handoff
	r.handoff = ""
	continuation := prompts.Render("plan.resume", map[string]any{
		"State": progress.State, "Summary": progress.Summary, "Fix": progress.Fix, "Prompt": prompt,
		"Handoff": reason, "Changes": changes,
	})
	if progress.State == workflow.Continuing {
		continuation += "\n\nFollow-up message:\n" + progress.FollowUp
	}
	return continuation, progress, ss.ClaudeID
}

func (e *Engine) hasCommitBase(r *stageRun) bool {
	e.mu.Lock()
	defer e.mu.Unlock()
	return r.plan.Stages[r.stage].CommitBase != ""
}

func (e *Engine) recoveredCommit(r *stageRun, wt string) bool {
	e.mu.Lock()
	ss := r.plan.Stages[r.stage]
	base := ss.CommitBase
	progress := ss.Progress
	e.mu.Unlock()
	if base == "" || progress == nil || (progress.State != workflow.Committing && progress.State != workflow.Idle) {
		return false
	}
	head, err := RevParse(wt, "HEAD")
	if err != nil || head == base || !IsAncestor(wt, base, head) {
		return false
	}
	status, err := git(wt, "status", "--porcelain")
	return err == nil && status == ""
}

func (e *Engine) runSession(ctx context.Context, r *stageRun, st Stage, wt string, out io.Writer) error {
	if e.recoveredCommit(r, wt) {
		return nil
	}
	prompt := stagePrompt(st)
	continuation, progress, claudeID := e.recovery(r, prompt)
	if progress.State == workflow.Idle && e.hasCommitBase(r) {
		return e.commitPending(r, st, wt, out)
	}
	opts := SessionOpts{Model: st.Model, Effort: st.Effort, PermissionMode: st.PermissionMode, ClaudeID: claudeID, Resume: claudeID != ""}
	if opts.Resume {
		err := e.runSessionAttempt(ctx, r, st, wt, out, opts, prompt, continuation, progress)
		if !errors.Is(err, errResumeUnavailable) {
			return err
		}
		tlog.Emit(out, tlog.Entry{Kind: tlog.KindBC, Text: "No se pudo retomar la conversación de Claude. Se abre una sesión con el contexto recuperado."})
	}
	opts.ClaudeID, opts.Resume = newClaudeID(), false
	return e.runSessionAttempt(ctx, r, st, wt, out, opts, prompt, continuation, progress)
}

var errResumeUnavailable = errors.New("Claude conversation unavailable")

func (e *Engine) runSessionAttempt(ctx context.Context, r *stageRun, st Stage, wt string, out io.Writer, opts SessionOpts, prompt, continuation string, progress workflow.Progress) error {
	s := r.plan
	e.setPhase(r, "starting")
	id, done, err := e.host.StartSession(wt, opts, out)
	if err != nil {
		if opts.Resume {
			return fmt.Errorf("%w: %v", errResumeUnavailable, err)
		}
		return err
	}
	finished := make(chan error, 1)
	var once sync.Once
	e.mu.Lock()
	r.session = id
	r.booted, r.boot = make(chan struct{}), &sync.Once{}
	e.bySession[id] = r
	s.Stages[st.ID].Session = id
	s.Stages[st.ID].ClaudeID = opts.ClaudeID
	_ = s.Save()
	e.mu.Unlock()
	defer func() {
		_ = e.host.Kill(id)
		e.wf.Disarm(id)
		e.mu.Lock()
		delete(e.bySession, id)
		e.mu.Unlock()
	}()
	commit := func() (bool, string, error) {
		e.setPhase(r, "committing")
		return e.commitStage(r, st, wt, out)
	}
	if err := e.wf.ArmWith(id, wt, s.Project, e.Config(s, st), out, func(err error) { once.Do(func() { finished <- err }) }, commit, func(p workflow.Progress) { e.checkpoint(r, p) }); err != nil {
		return err
	}
	e.publish(s, st.ID, "🖥 sesión "+id+" (bc attach "+id+")")
	warn := time.NewTimer(e.BootTimeout)
	defer warn.Stop()
wait:
	for {
		select {
		case <-r.booted:
			break wait
		case <-warn.C:
			if opts.Resume {
				return errResumeUnavailable
			}
			e.publish(s, st.ID, "⏳ la sesión "+id+" no arrancó todavía (¿diálogo de confianza?). Revisala con: bc attach "+id)
		case <-done:
			if opts.Resume {
				return errResumeUnavailable
			}
			return fmt.Errorf("%w: la sesión %s terminó antes de empezar", errInterrupted, id)
		case <-ctx.Done():
			return errCancelled
		}
	}
	e.setPhase(r, "running")
	if err := e.wf.Resume(id, prompt, continuation, progress); err != nil {
		return err
	}
	select {
	case err = <-finished:
	case <-done:
		select {
		case err = <-finished:
		default:
			return fmt.Errorf("%w: la sesión %s terminó sin completar la etapa", errInterrupted, id)
		}
	case <-ctx.Done():
		return errCancelled
	}
	if err != nil || !s.Plan.Has(FinishCommit) {
		return err
	}
	return e.commitPending(r, st, wt, out)
}

// commitPending commits whatever the agent left uncommitted.
func (e *Engine) commitPending(r *stageRun, st Stage, wt string, out io.Writer) error {
	e.setPhase(r, "committing")
	if ok, err := CommitAll(wt, fmt.Sprintf("chore(%s): cambios pendientes de la etapa", st.ID)); err != nil {
		return err
	} else if ok {
		tlog.Emit(out, tlog.Entry{Kind: tlog.KindBC, Text: "quedaban cambios sin commitear: commit automático"})
	}
	return nil
}

// runHeadless drives a workflow.Machine with backend runs: Inject becomes an
// implement run (or the commit), Delegate a check run.
func (e *Engine) runHeadless(ctx context.Context, r *stageRun, st Stage, wt string, out io.Writer) error {
	s := r.plan
	id := "h" + newID()
	e.mu.Lock()
	r.session, r.headless = id, true
	e.bySession[id] = r
	s.Stages[st.ID].Session = id
	_ = s.Save()
	e.mu.Unlock()

	if e.recoveredCommit(r, wt) {
		return nil
	}
	m := workflow.NewMachine(e.Config(s, st))
	// The stage's agent is read on every run: the user may switch it.
	agentSpec := func() workflow.AgentSpec {
		e.mu.Lock()
		defer e.mu.Unlock()
		cur, _ := s.Plan.Stage(st.ID)
		return workflow.AgentSpec{Backend: cur.Backend, Model: cur.Model, Effort: cur.Effort}
	}
	prompt := stagePrompt(st)
	continuation, progress, _ := e.recovery(r, prompt)
	if progress.State == workflow.Idle && e.hasCommitBase(r) {
		return e.commitPending(r, st, wt, out)
	}
	var acts []workflow.Action
	first := st.Kind != KindCheckpoint
	switch {
	case progress.State == workflow.Committing:
		acts = m.ResumeCommit(prompt, progress)
	case progress.PendingFollowUp():
		acts = m.ResumePendingFollowUp(prompt, progress)
		first = false
	case st.Kind == KindCheckpoint:
		m.Begin("")
		acts = m.Stop(CheckpointBrief(s, st))
	case progress.State == workflow.Checking || progress.State == workflow.AwaitingApproval:
		acts = m.ResumeChecks(prompt, progress)
		first = false
	default:
		acts = m.ResumeWork(prompt, continuation, progress)
	}
	e.checkpoint(r, m.Progress())
	for {
		for len(acts) > 0 {
			a := acts[0]
			acts = acts[1:]
			if ctx.Err() != nil {
				return errCancelled
			}
			switch a.Kind {
			case workflow.Inject:
				if m.State == workflow.Committing {
					e.setPhase(r, "committing")
					handled, prompt, err := e.commitStage(r, st, wt, out)
					if err != nil {
						return err
					}
					if !handled {
						spec := agentSpec()
						tlog.Emit(out, tlog.Entry{Kind: tlog.KindPhase, Text: fmt.Sprintf("commit (%s)", firstNonEmpty(spec.Backend, "claude"))})
						if _, err := e.run(ctx, out, workflow.Delegation{Role: "commit", Brief: prompt, Dir: wt,
							Project: s.Project, Agent: spec, Out: out, Session: id}); err != nil {
							if ctx.Err() != nil {
								return errCancelled
							}
							tlog.Emit(out, tlog.Entry{Kind: tlog.KindBC, Text: fmt.Sprintf("el agente no pudo commitear: %v", err), Error: true})
						}
					}
					acts = append(m.Stop(""), acts...)
					e.checkpoint(r, m.Progress())
					if err := e.commitPending(r, st, wt, out); err != nil {
						return err
					}
					continue
				}
				brief := a.Text
				phase := "implementing"
				if !first || m.State == workflow.Fixing {
					phase = "fixing"
					if !first && st.Prompt != "" {
						brief = prompts.Render("plan.fix_context", map[string]any{"Prompt": st.Prompt, "Text": a.Text})
					}
				}
				first = false
				e.setPhase(r, phase)
				spec := agentSpec()
				tlog.Emit(out, tlog.Entry{Kind: tlog.KindPhase, Text: fmt.Sprintf("%s (%s)", phase, firstNonEmpty(spec.Backend, "claude"))})
				ans, err := e.run(ctx, out, workflow.Delegation{Role: "implement", Brief: workflow.WithReadyInstruction(brief), Dir: wt,
					Project: s.Project, Agent: spec, Out: out, Session: id})
				if err != nil {
					return fmt.Errorf("implement: %w", err)
				}
				if m.State == workflow.Continuing {
					acts = append(m.AgentStop(ans), acts...)
					e.checkpoint(r, m.Progress())
					continue
				}
				summary, ready := workflow.Confirmed(ans)
				if !ready {
					return fmt.Errorf("%w: el agente headless terminó sin confirmar con %s", errInterrupted, workflow.ReadyMarker)
				}
				acts = append(m.Stop(summary), acts...)
				e.checkpoint(r, m.Progress())
			case workflow.Delegate:
				// A group's steps arrive together: run them in parallel.
				group := []workflow.Action{a}
				for len(acts) > 0 && acts[0].Kind == workflow.Delegate {
					group, acts = append(group, acts[0]), acts[1:]
				}
				names := make([]string, len(group))
				for i, g := range group {
					names[i] = g.Role
				}
				e.setPhase(r, strings.Join(names, " + "))
				answers := make([]string, len(group))
				errs := make([]error, len(group))
				var wg sync.WaitGroup
				for i, g := range group {
					wg.Add(1)
					go func() {
						defer wg.Done()
						w := out
						if len(group) > 1 {
							w = tlog.WithStep(out, g.Role)
						}
						tlog.Emit(w, tlog.Entry{Kind: tlog.KindPhase, Text: g.Role})
						d := workflow.StepDelegation(g.Step, g.Text)
						d.Dir, d.Project, d.Out = wt, s.Project, w
						d.Session = id
						d.Group, d.Round = m.CheckPosition()
						answers[i], errs[i] = e.run(ctx, w, d)
					}()
				}
				wg.Wait()
				if ctx.Err() != nil {
					return errCancelled
				}
				var next []workflow.Action
				for i, g := range group {
					next = append(next, m.Result(g.Role, answers[i], errs[i])...)
				}
				acts = append(next, acts...)
				e.checkpoint(r, m.Progress())
			case workflow.Notify:
				e.notice(s, st.ID, id, a.Text, a.Ask)
			case workflow.Done:
				return nil
			}
		}
		if m.State != workflow.AwaitingApproval && m.State != workflow.AwaitingChecks {
			return fmt.Errorf("etapa detenida en estado %s", m.State)
		}
		e.mu.Lock()
		r.decisionSent = false
		e.mu.Unlock()
		e.setPhase(r, string(m.State))
		select {
		case d := <-r.decide:
			e.setPhase(r, "")
			if d.checkID != "" {
				var err error
				acts, err = m.DecideChecks(d.checkID, d.approve)
				if err != nil {
					return err
				}
			} else if d.approve {
				acts = m.Approve()
			} else {
				acts = m.Reject(d.feedback)
			}
			e.checkpoint(r, m.Progress())
		case <-ctx.Done():
			return errCancelled
		}
	}
}

func firstNonEmpty(a, b string) string {
	if a != "" {
		return a
	}
	return b
}

func newClaudeID() string {
	var b [16]byte
	_, _ = rand.Read(b[:])
	b[6] = b[6]&0x0f | 0x40
	b[8] = b[8]&0x3f | 0x80
	return fmt.Sprintf("%x-%x-%x-%x-%x", b[:4], b[4:6], b[6:8], b[8:10], b[10:])
}

func newID() string {
	b := make([]byte, 3)
	_, _ = rand.Read(b)
	return hex.EncodeToString(b)
}

// stageExcludes are the refs whose commits are not a stage's own: the plan
// base and its dependencies' branches.
func stageExcludes(s *State, stage string) []string {
	excl := []string{s.Base}
	if st, ok := s.Plan.Stage(stage); ok {
		for _, d := range st.DependsOn {
			excl = append(excl, BranchName(s.ID, d))
		}
	}
	return excl
}

// handoffPrompt is what the main session is asked once every stage is done.
func (e *Engine) handoffPrompt(s *State) string {
	p := s.Plan
	var branches, worktrees []string
	if p.Has(FinishCommit) {
		for _, id := range p.MergeOrder() {
			branches = append(branches, BranchName(s.ID, id))
		}
	} else {
		for _, id := range p.MergeOrder() {
			worktrees = append(worktrees, e.worktree(s, id))
		}
	}
	list := func(xs []string) string {
		if len(xs) == 0 {
			return ""
		}
		return "- " + strings.Join(xs, "\n- ")
	}
	base := p.Merge.PRBase
	if base == "" {
		base = firstNonEmpty(CurrentBranch(s.Project), "main")
	}
	return prompts.Render("plan.merge", map[string]any{"Plan": s.ID, "Branches": list(branches), "Worktrees": list(worktrees),
		"Instructions": p.Merge.Instructions, "Merge": p.Has(FinishMerge), "Tests": p.Has(FinishTests), "Push": p.Has(FinishPush),
		"PR": p.Has(FinishPR), "Clean": p.Has(FinishClean), "PRBranch": prBranch(s), "PRBase": base})
}

// prBranch is where the stages are merged when the plan opens a PR.
func prBranch(s *State) string {
	return firstNonEmpty(s.Plan.Merge.Branch, "plan/"+s.ID)
}

// DefaultHandoffModel runs the finish steps when no main session can.
const DefaultHandoffModel = "sonnet"

// HandoffOff as the handoff model: never open a session for the finish steps.
const HandoffOff = "none"

// NewSession, passed to Handoff, opens a session for the finish steps.
const NewSession = "new"

// finish hands the finish steps to the main session (schedule already
// listed them), or to a session of its own when that one is gone.
func (e *Engine) finish(s *State) {
	e.mu.Lock()
	main, status := s.MainSession, s.Step(StepHandoff).Status
	e.mu.Unlock()
	if status == StepSkipped {
		e.publish(s, "", "🏁 plan terminado")
		return
	}
	e.handoff(s, true, main)
}

// handoff sends the finish steps to the first of sessions that takes them.
// When none does and open is set, bc opens a session for them.
func (e *Engine) handoff(s *State, open bool, sessions ...string) {
	e.handoffMu.Lock()
	defer e.handoffMu.Unlock()
	prompt := e.handoffPrompt(s)
	got, auto, why := "", false, "no hay sesión principal (el plan se envió desde fuera de una sesión de bc)"
	for _, id := range sessions {
		if id == "" {
			continue
		}
		err := e.host.Send(id, prompt, true)
		if err == nil {
			got = id
			break
		}
		why = "no se pudo enviar a la sesión " + id + ": " + err.Error()
	}
	if got != "" {
		e.mu.Lock()
		auto = s.HandoffAuto && s.Handoff == got // still the session bc opened
		e.mu.Unlock()
	} else if open {
		id, err := e.handoffSession(s, prompt)
		if err != nil {
			why += "; tampoco se pudo abrir una: " + err.Error()
		}
		got, auto = id, id != ""
	}
	e.mu.Lock()
	if got == "" {
		_ = s.SetFinish(StepHandoff, StepFailed, why)
		_ = s.Save()
		e.mu.Unlock()
		e.publish(s, "", "🏁 etapas terminadas, pero "+why+" (bc plan handoff "+s.ID+" --session <id>); o pedile esto a Claude:\n\n"+prompt)
		return
	}
	s.Handoff, s.HandoffAuto = got, auto
	_ = s.SetFinish(StepHandoff, StepDone, "")
	s.Step(StepHandoff).Note = "" // why an earlier attempt failed
	for i := 1; i < len(s.Final); i++ {
		if st := s.Final[i].Status; st == StepPending || st == StepFailed {
			s.Final[i].Status, s.Final[i].Updated = StepSent, time.Now()
		}
	}
	_ = s.Save()
	e.mu.Unlock()
	e.publish(s, "", "🏁 etapas terminadas: le pasé los pasos finales ("+strings.Join(e.pendingSteps(s), ", ")+") a la sesión "+got+
		map[bool]string{true: ", abierta por bc (bc attach " + got + ")", false: ""}[auto])
}

// handoffSession gives prompt to a session bc owns: the one already finishing
// another plan of the project (two would merge in the same checkout at once),
// else a new one in the project. It returns "" when that is turned off.
func (e *Engine) handoffSession(s *State, prompt string) (string, error) {
	model := ""
	if e.HandoffModel != nil {
		model = e.HandoffModel()
	}
	if model = firstNonEmpty(model, DefaultHandoffModel); model == HandoffOff {
		return "", nil
	}
	prompt += "\n\n" + prompts.Render("agent.ask", nil)
	e.mu.Lock()
	var busy []string
	for _, o := range e.plans {
		if o != s && o.Project == s.Project && o.HandoffAuto && o.Handoff != "" && !o.Finished() {
			busy = append(busy, o.Handoff)
		}
	}
	opts := SessionOpts{Model: model, ClaudeID: newClaudeID(), Name: "finish " + s.ID, Prompt: prompt,
		PermissionMode: firstNonEmpty(s.Plan.Defaults.PermissionMode, DefaultPermissionMode)}
	e.mu.Unlock()
	for _, id := range busy {
		if e.host.Send(id, prompt, true) == nil {
			return id, nil
		}
	}
	id, done, err := e.host.StartSession(s.Project, opts, nil)
	if err != nil {
		return "", err
	}
	go func() {
		<-done
		e.handoffExited(id)
	}()
	return id, nil
}

// handoffExited reports the plans whose finish steps a session bc opened left
// undone when it ended.
func (e *Engine) handoffExited(id string) {
	e.handoffMu.Lock() // the handoff that opened it has been recorded
	defer e.handoffMu.Unlock()
	e.MainStopped(id) // a merge it did not report still counts
	e.mu.Lock()
	var left []*State
	for _, s := range e.plans {
		if s.Handoff != id || !s.HandoffAuto || s.Finished() {
			continue
		}
		_ = s.SetFinish(StepHandoff, StepFailed, "la sesión "+id+" terminó sin completar los pasos finales")
		for i := 1; i < len(s.Final); i++ {
			if s.Final[i].Status == StepSent {
				s.Final[i].Status, s.Final[i].Updated = StepPending, time.Now()
			}
		}
		_ = s.Save()
		left = append(left, s)
	}
	e.mu.Unlock()
	for _, s := range left {
		e.publish(s, "", "⚠️ la sesión "+id+" terminó sin completar los pasos finales. Reenvialos con: bc plan handoff "+s.ID)
	}
}

// closeHandoff ends a session bc opened once every plan it was given is
// finished. One with a failed step stays open for the user.
func (e *Engine) closeHandoff(id string) {
	e.mu.Lock()
	mine := false
	for _, s := range e.plans {
		if s.Handoff != id || !s.HandoffAuto {
			continue
		}
		if !s.Finished() {
			e.mu.Unlock()
			return
		}
		mine = true
	}
	e.mu.Unlock()
	if mine {
		_ = e.host.Kill(id)
	}
}

func (e *Engine) pendingSteps(s *State) []string {
	e.mu.Lock()
	defer e.mu.Unlock()
	var out []string
	for _, f := range s.Final {
		if f.Name != StepHandoff && f.Status != StepDone && f.Status != StepSkipped {
			out = append(out, f.Name)
		}
	}
	return out
}

// Handoff (re)sends the finish steps of a plan whose stages are done, to
// session or, when "", to the session that got them before, the main session
// or a new one. NewSession opens one right away.
func (e *Engine) Handoff(planID, session string) error {
	s, err := e.get(planID)
	if err != nil {
		return err
	}
	e.mu.Lock()
	if !s.Complete() {
		e.mu.Unlock()
		return fmt.Errorf("plan %s still has stages to finish (%s)", planID, s.Summary())
	}
	if len(s.Final) == 0 {
		s.InitFinish()
	}
	s.MergeSent = true
	prev, main := s.Handoff, s.MainSession
	e.mu.Unlock()
	switch session {
	case "":
		e.handoff(s, true, prev, main)
	case NewSession:
		e.handoff(s, true)
	default:
		e.handoff(s, false, session)
	}
	e.mu.Lock()
	st := *s.Step(StepHandoff)
	e.mu.Unlock()
	if st.Status == StepFailed {
		return errors.New(st.Note)
	}
	return nil
}

// mergeTarget is the ref the stage branches must be in once merged.
func mergeTarget(s *State) string {
	if s.Plan.Has(FinishPR) && branchExists(s.Project, prBranch(s)) {
		return prBranch(s)
	}
	return "HEAD"
}

// verifyMerge checks in git which stage branches are in the merge target and
// returns the missing ones; ok is false when the plan has no merge step.
// Call without e.mu.
func (e *Engine) verifyMerge(s *State) (missing []string, ok bool) {
	e.mu.Lock()
	if s.Step(FinishMerge) == nil {
		e.mu.Unlock()
		return nil, false
	}
	project, order, planID := s.Project, s.Plan.MergeOrder(), s.ID
	e.mu.Unlock()
	target := mergeTarget(s)
	merged := map[string]bool{}
	for _, id := range order {
		b := BranchName(planID, id)
		merged[b] = IsAncestor(project, b, target)
		if !merged[b] {
			missing = append(missing, b)
		}
	}
	e.mu.Lock()
	if st := s.Step(FinishMerge); st != nil {
		st.Merged = merged
	}
	e.mu.Unlock()
	return missing, true
}

// Step records a finish step reported by the main session (or the user).
// A merge reported done is checked in git first.
func (e *Engine) Step(planID, name, status, note string) error {
	s, err := e.get(planID)
	if err != nil {
		return err
	}
	if name == FinishMerge && status == StepDone {
		if missing, ok := e.verifyMerge(s); ok && len(missing) > 0 {
			e.mu.Lock()
			_ = s.SetFinish(name, StepFailed, "faltan: "+strings.Join(missing, ", "))
			_ = s.Save()
			e.mu.Unlock()
			e.event(s, "", "")
			return fmt.Errorf("merge is not done: %s not merged into %s", strings.Join(missing, ", "), mergeTarget(s))
		}
	}
	e.mu.Lock()
	err = s.SetFinish(name, status, note)
	_ = s.Save()
	finished := s.Finished()
	e.mu.Unlock()
	if err != nil {
		return err
	}
	e.publish(s, "", stepNotice(name, status, note))
	if finished {
		e.publish(s, "", "🏁 plan "+s.ID+" completo")
	}
	return nil
}

func stepNotice(name, status, note string) string {
	icon := map[string]string{StepDone: "✅", StepFailed: "❌", StepSkipped: "⏭", StepSent: "📨", StepPending: "⏳"}[status]
	text := fmt.Sprintf("%s paso final %s: %s", icon, name, status)
	if note != "" {
		text += " (" + note + ")"
	}
	return text
}

// MainStopped is called when a session ends its turn: if it got a plan's
// finish steps, the merge is checked in git and marked done once every
// stage branch is in.
func (e *Engine) MainStopped(session string) {
	if session == "" {
		return
	}
	e.mu.Lock()
	var plans []*State
	for _, s := range e.plans {
		if s.Handoff != session {
			continue
		}
		if st := s.Step(FinishMerge); st != nil && st.Status != StepDone && st.Status != StepSkipped {
			plans = append(plans, s)
		}
	}
	e.mu.Unlock()
	for _, s := range plans {
		missing, ok := e.verifyMerge(s)
		if !ok {
			continue
		}
		e.mu.Lock()
		if len(missing) == 0 {
			_ = s.SetFinish(FinishMerge, StepDone, "")
		}
		_ = s.Save()
		e.mu.Unlock()
		if len(missing) == 0 {
			e.publish(s, "", stepNotice(FinishMerge, StepDone, ""))
		} else {
			e.event(s, "", "")
		}
	}
}

// Approve / Reject a stage waiting for approval.
func (e *Engine) Approve(planID, stage string) error {
	return e.decideStage(planID, stage, decision{approve: true})
}
func (e *Engine) Reject(planID, stage, fb string) error {
	return e.decideStage(planID, stage, decision{feedback: fb})
}

func (e *Engine) decideStage(planID, stage string, d decision) error {
	e.mu.Lock()
	r := e.runs[key(planID, stage)]
	e.mu.Unlock()
	if r == nil {
		return fmt.Errorf("stage %s/%s is not running", planID, stage)
	}
	return e.decideRun(r, d)
}

func (e *Engine) decideRun(r *stageRun, d decision) error {
	e.mu.Lock()
	sess, headless := r.session, r.headless
	if headless {
		defer e.mu.Unlock()
		ss := r.plan.Stages[r.stage]
		if e.runs[key(r.plan.ID, r.stage)] != r {
			return fmt.Errorf("stage %s is no longer running", r.stage)
		}
		if d.checkID != "" {
			if ss.Phase != string(workflow.AwaitingChecks) || ss.Progress == nil || ss.Progress.CheckDecision != d.checkID {
				return fmt.Errorf("this turn no longer has a pending checks decision")
			}
		} else if ss.Phase != string(workflow.AwaitingApproval) {
			return fmt.Errorf("stage %s is not waiting for approval", r.stage)
		}
		if r.decisionSent {
			return fmt.Errorf("stage %s already has a pending decision", r.stage)
		}
		r.decisionSent = true
		r.decide <- d
		return nil
	}
	e.mu.Unlock()
	if sess == "" {
		return fmt.Errorf("stage %s is not waiting for approval", r.stage)
	}
	if d.approve {
		return e.wf.Approve(sess)
	}
	return e.wf.Reject(sess, d.feedback)
}

// DecideChecksSession handles a decision restored after switching a stage to a headless agent.
func (e *Engine) DecideChecksSession(id, checkID string, run bool) (bool, error) {
	e.mu.Lock()
	r := e.bySession[id]
	headless := r != nil && r.headless
	e.mu.Unlock()
	if !headless {
		return false, nil
	}
	if checkID == "" {
		return true, fmt.Errorf("checks decision ID is required")
	}
	return true, e.decideRun(r, decision{approve: run, checkID: checkID})
}

// DecideSession approves or rejects the headless stage with pseudo-session
// id (used by channels that only know session ids). ok is false when id is
// not a plan stage.
func (e *Engine) DecideSession(id string, approve bool, fb string) (ok bool, err error) {
	e.mu.Lock()
	r := e.bySession[id]
	e.mu.Unlock()
	if r == nil {
		return false, nil
	}
	return true, e.decideRun(r, decision{approve: approve, feedback: fb})
}

// Retry re-runs a failed/interrupted/cancelled/blocked stage.
func (e *Engine) Retry(planID, stage string) error {
	s, err := e.get(planID)
	if err != nil {
		return err
	}
	e.mu.Lock()
	err = s.Retry(stage)
	if err == nil {
		s.MergeSent, s.Final, s.Handoff, s.HandoffAuto = false, nil, "", false
	}
	e.mu.Unlock()
	if err != nil {
		return err
	}
	e.schedule(s)
	return nil
}

// StageEdit changes a stage's options before it runs. Nil fields are kept;
// an empty string clears the option (the plan default applies again).
type StageEdit struct {
	CheckAgents    map[string]CheckAgentEdit `json:"check_agents,omitempty"`
	Executor       *string                   `json:"executor,omitempty"`
	Backend        *string                   `json:"backend,omitempty"`
	Model          *string                   `json:"model,omitempty"`
	Effort         *string                   `json:"effort,omitempty"`
	PermissionMode *string                   `json:"permission_mode,omitempty"`
	TestsBy        *string                   `json:"tests_by,omitempty"`
	OnDone         *string                   `json:"on_done,omitempty"`
	Checks         *[]string                 `json:"checks,omitempty"`
	MaxRounds      *int                      `json:"max_rounds,omitempty"`
	// Compact sets when the stage's session is compacted while its steps run;
	// a threshold of -1 clears it (the project's setting applies again).
	Compact *workflow.Compact `json:"compact,omitempty"`
	// Steps replaces the steps that run after each turn (and clears Checks).
	Steps *[]workflow.Group `json:"steps,omitempty"`
	// MaxParallel is a plan setting (stage ""): stages running at once.
	MaxParallel *int `json:"max_parallel,omitempty"`
	// Finish, MergeBranch and PRBase are plan settings (stage ""): the steps
	// once every stage is done, and where a PR is merged and opened against.
	Finish      *[]string `json:"finish,omitempty"`
	MergeBranch *string   `json:"merge_branch,omitempty"`
	PRBase      *string   `json:"pr_base,omitempty"`
	// Prompt replaces a stage's prompt (prompt_file is dropped: it was
	// already inlined when the plan was loaded).
	Prompt *string `json:"prompt,omitempty"`
}

func (ed StageEdit) apply(o *Opts) {
	set := func(dst *string, v *string) {
		if v != nil {
			*dst = strings.TrimSpace(*v)
		}
	}
	set(&o.Executor, ed.Executor)
	set(&o.Backend, ed.Backend)
	set(&o.Model, ed.Model)
	set(&o.Effort, ed.Effort)
	set(&o.PermissionMode, ed.PermissionMode)
	set(&o.TestsBy, ed.TestsBy)
	set(&o.OnDone, ed.OnDone)
	if ed.Checks != nil {
		c := append([]string{}, (*ed.Checks)...)
		o.Checks = &c
	}
	if ed.MaxRounds != nil {
		n := *ed.MaxRounds
		o.MaxRounds = &n
	}
	if ed.Compact != nil {
		c := *ed.Compact
		o.Compact = &c
		if c.Threshold < 0 {
			o.Compact = nil
		}
	}
	if ed.Steps != nil {
		g := workflow.Normalize(*ed.Steps)
		o.Steps, o.Checks = &g, nil
	}
}

// EditStage changes the options of a stage that has not started yet, or,
// with stage "", the plan defaults (they apply to the stages not started
// yet, e.g. on_done: ask to confirm before every stage). check, if set,
// validates the edited plan further (e.g. that backends exist).
func (e *Engine) EditStage(planID, stage string, ed StageEdit, check func(project string, p *Plan) error) error {
	return e.editStage(planID, stage, ed, check, stoppedStatus)
}

// stoppedStatus is true for the stages that are not running nor done: their
// options can be edited (a retry then runs them with the new ones).
func stoppedStatus(st Status) bool {
	switch st {
	case Pending, Failed, Interrupted, Cancelled, Blocked:
		return true
	}
	return false
}

func (e *Engine) editStage(planID, stage string, ed StageEdit, check func(project string, p *Plan) error, editable func(Status) bool) error {
	e.mu.Lock()
	s, ok := e.plans[planID]
	if !ok {
		e.mu.Unlock()
		return fmt.Errorf("no plan %q", planID)
	}
	if stage == "" {
		if s.Complete() {
			e.mu.Unlock()
			return fmt.Errorf("plan %s already finished", planID)
		}
	} else if ss := s.Stages[stage]; ss == nil {
		e.mu.Unlock()
		return fmt.Errorf("no stage %q in %s", stage, planID)
	} else if !editable(ss.Status) {
		e.mu.Unlock()
		return fmt.Errorf("stage %s is %s: only stages that are not running nor done can be edited", stage, ss.Status)
	}
	// Edit a copy and swap it in only when valid.
	b, _ := json.Marshal(s.Plan)
	var p Plan
	_ = json.Unmarshal(b, &p)
	project, handedOff, original := s.Project, s.MergeSent, s.Plan
	e.mu.Unlock()
	found := stage == ""
	if found {
		ed.apply(&p.Defaults)
	}
	if ed.MaxParallel != nil {
		if stage != "" {
			return fmt.Errorf("max_parallel is a plan setting, not a stage one")
		}
		if *ed.MaxParallel < 1 {
			return fmt.Errorf("max_parallel must be at least 1")
		}
		p.MaxParallel = *ed.MaxParallel
	}
	if ed.Prompt != nil && stage == "" {
		return fmt.Errorf("prompt is a stage setting, not a plan one")
	}
	if ed.Finish != nil || ed.MergeBranch != nil || ed.PRBase != nil {
		if stage != "" {
			return fmt.Errorf("finish steps are a plan setting, not a stage one")
		}
		if handedOff {
			return fmt.Errorf("plan %s already handed off its finish steps", planID)
		}
		if ed.Finish != nil {
			f := append([]string{}, (*ed.Finish)...)
			p.Finish = &f
		}
		if ed.MergeBranch != nil {
			p.Merge.Branch = strings.TrimSpace(*ed.MergeBranch)
		}
		if ed.PRBase != nil {
			p.Merge.PRBase = strings.TrimSpace(*ed.PRBase)
		}
	}
	for i := range p.Stages {
		if stage != "" && p.Stages[i].ID == stage {
			ed.apply(&p.Stages[i].Opts)
			if ed.Prompt != nil {
				p.Stages[i].Prompt, p.Stages[i].PromptFile = strings.TrimSpace(*ed.Prompt), ""
			}
			found = true
		}
	}
	if !found {
		return fmt.Errorf("no stage %q in %s", stage, planID)
	}
	e.mu.Lock()
	err := func() error {
		if e.plans[planID] != s || s.Plan != original {
			return fmt.Errorf("plan %s changed meanwhile", planID)
		}
		if stage != "" && !editable(s.Stages[stage].Status) {
			return fmt.Errorf("stage %s changed meanwhile (%s)", stage, s.Stages[stage].Status)
		}
		if stage == "" && (s.Complete() || handedOff != s.MergeSent) {
			return fmt.Errorf("plan %s advanced meanwhile", planID)
		}
		if len(ed.CheckAgents) > 0 {
			if stage != "" {
				return fmt.Errorf("check_agents is a plan setting")
			}
			if err := applyCheckEdits(&p, s, ed.CheckAgents); err != nil {
				return err
			}
		}
		if err := p.Validate(); err != nil {
			return err
		}
		if check != nil {
			if err := check(project, &p); err != nil {
				return err
			}
		}
		s.Plan = &p
		if err := s.Save(); err != nil {
			s.Plan = original
			return err
		}
		if b, err := yaml.Marshal(&p); err == nil {
			_ = os.WriteFile(filepath.Join(filepath.Dir(s.path), "plan.yml"), b, 0o600)
		}
		return nil
	}()
	waiting := err == nil && s.Started && len(s.Ready()) > 0
	e.mu.Unlock()
	if err != nil {
		return err
	}
	e.event(s, stage, "")
	if waiting {
		// A higher limit lets waiting stages start now.
		e.schedule(s)
	}
	return nil
}

// Delete removes a plan from the history: its worktrees and its state (logs
// included). The stage branches (bc/<plan>/*) are kept, since they may hold
// work not merged yet. Running plans must be cancelled first.
func (e *Engine) Delete(planID string) error {
	if err := e.Clean(planID); err != nil {
		return err
	}
	e.mu.Lock()
	s, ok := e.plans[planID]
	if !ok {
		e.mu.Unlock()
		return fmt.Errorf("no plan %q", planID)
	}
	delete(e.plans, planID)
	dir := filepath.Dir(s.path)
	e.mu.Unlock()
	if s.path != "" {
		if err := os.RemoveAll(dir); err != nil {
			return err
		}
	}
	e.Questions.Cancel(func(q ask.Question) bool { return q.Plan == planID })
	e.event(s, "", "")
	return nil
}

// CancelStage stops one stage: a running one is cancelled (its dependents
// wait), a pending or blocked one is marked cancelled. Retry runs it again.
func (e *Engine) CancelStage(planID, stage string) error {
	s, err := e.get(planID)
	if err != nil {
		return err
	}
	e.mu.Lock()
	r := e.runs[key(planID, stage)]
	ss := s.Stages[stage]
	if ss == nil {
		e.mu.Unlock()
		return fmt.Errorf("no stage %q in %s", stage, planID)
	}
	if r == nil {
		if ss.Status != Pending && ss.Status != Blocked {
			e.mu.Unlock()
			return fmt.Errorf("stage %s is %s, not running", stage, ss.Status)
		}
		ss.Status = Cancelled
		_ = s.Save()
		e.mu.Unlock()
		e.publish(s, stage, "⏹ etapa cancelada")
		e.schedule(s)
		return nil
	}
	e.mu.Unlock()
	r.cancel()
	return nil
}

// Notify publishes a notice about a stage (e.g. its session looks stuck).
func (e *Engine) Notify(planID, stage, text string) {
	if s, err := e.get(planID); err == nil {
		e.publish(s, stage, text)
	}
}

// AgentSwitcher is implemented by hosts that can hand a running headless
// agent's work to another agent (the daemon). parent is the stage's session
// id; it reports whether a run of one of roles was switched.
type AgentSwitcher interface {
	SwitchAgent(parent string, roles []string, to workflow.AgentSpec) bool
}

// SwitchStage changes the agent of a stage (executor, backend, model,
// effort). A stopped stage is edited and retried. A running headless stage
// hands its current implement run to the new agent (or uses it from its
// next run); a running session stage, or a change of executor, restarts the
// stage with the new agent, which continues the work in the worktree.
func (e *Engine) SwitchStage(planID, stage string, ed StageEdit, check func(project string, p *Plan) error) error {
	s, err := e.get(planID)
	if err != nil {
		return err
	}
	e.mu.Lock()
	r := e.runs[key(planID, stage)]
	ss := s.Stages[stage]
	var before Stage
	if ss != nil {
		before, _ = s.Plan.Stage(stage)
	}
	e.mu.Unlock()
	if ss == nil {
		return fmt.Errorf("no stage %q in %s", stage, planID)
	}
	if r == nil {
		if err := e.EditStage(planID, stage, ed, check); err != nil {
			return err
		}
		e.mu.Lock()
		status := s.Stages[stage].Status
		e.mu.Unlock()
		if status == Pending {
			return nil
		}
		return e.Retry(planID, stage)
	}
	running := func(st Status) bool { return st == Running }
	if err := e.editStage(planID, stage, ed, check, running); err != nil {
		return err
	}
	e.mu.Lock()
	after, _ := s.Plan.Stage(stage)
	headless, session, attempt := r.headless, r.session, r.attempt
	e.mu.Unlock()
	if after.Kind == KindCheckpoint || (headless && after.Executor == before.Executor) {
		spec := workflow.AgentSpec{Backend: after.Backend, Model: after.Model, Effort: after.Effort}
		switched := false
		if sw, ok := e.host.(AgentSwitcher); ok && session != "" {
			switched = sw.SwitchAgent(session, []string{"implement", "commit"}, spec)
		}
		msg := "🔁 agente de la etapa: " + agentLabel(after)
		if !switched {
			msg += " (desde su próxima corrida)"
		}
		e.publish(s, stage, msg)
		return nil
	}
	if attempt == nil {
		return fmt.Errorf("stage %s is starting: try again", stage)
	}
	attempt(&restartCause{reason: "cambio de agente pedido por el usuario"})
	return nil
}

// Cancel stops a plan: running stages are cancelled, pending ones too.
func (e *Engine) Cancel(planID string) error {
	s, err := e.get(planID)
	if err != nil {
		return err
	}
	e.mu.Lock()
	s.Started = false
	var runs []*stageRun
	for _, r := range e.runs {
		if r.plan == s {
			runs = append(runs, r)
		}
	}
	for _, st := range s.Stages {
		if st.Status == Pending || st.Status == Blocked {
			st.Status = Cancelled
		}
	}
	_ = s.Save()
	e.mu.Unlock()
	for _, r := range runs {
		r.cancel()
	}
	e.publish(s, "", "⏹ plan cancelado")
	return nil
}

// Clean removes the worktrees of a plan that is not running (branches stay).
func (e *Engine) Clean(planID string) error {
	s, err := e.get(planID)
	if err != nil {
		return err
	}
	e.mu.Lock()
	for _, r := range e.runs {
		if r.plan == s {
			e.mu.Unlock()
			return fmt.Errorf("plan %s has running stages (bc plan cancel %s)", planID, planID)
		}
	}
	e.mu.Unlock()
	var errs []error
	for _, st := range s.Plan.Stages {
		if err := RemoveWorktree(s.Project, e.worktree(s, st.ID)); err != nil {
			errs = append(errs, err)
		}
	}
	_ = os.Remove(filepath.Join(e.store.ProjectDir(s.Project), "worktrees", s.ID))
	err = errors.Join(errs...)
	e.mu.Lock()
	for _, st := range s.Stages {
		st.Worktree = ""
	}
	cleaned := false
	if st := s.Step(FinishClean); st != nil && err == nil && st.Status != StepDone {
		_ = s.SetFinish(FinishClean, StepDone, "")
		cleaned = true
	}
	_ = s.Save()
	e.mu.Unlock()
	if cleaned {
		e.publish(s, "", stepNotice(FinishClean, StepDone, ""))
	}
	return err
}

// List describes every plan, newest first.
func (e *Engine) List() string {
	e.mu.Lock()
	defer e.mu.Unlock()
	ps := make([]*State, 0, len(e.plans))
	for _, s := range e.plans {
		ps = append(ps, s)
	}
	sort.Slice(ps, func(i, j int) bool { return ps[i].Created.After(ps[j].Created) })
	var sb strings.Builder
	w := tabwriter.NewWriter(&sb, 0, 4, 2, ' ', 0)
	fmt.Fprintln(w, "PLAN\tSTATE\tSTAGES\tPROJECT")
	for _, s := range ps {
		state := "stopped"
		switch {
		case s.Finished() || (s.Complete() && len(s.Final) == 0):
			state = "done"
		case s.Complete():
			state = "finishing"
		case s.Started:
			state = "running"
		}
		fmt.Fprintf(w, "%s\t%s\t%s\t%s\n", s.ID, state, s.Summary(), s.Project)
	}
	w.Flush()
	return strings.TrimRight(sb.String(), "\n")
}

// Status describes one plan.
func (e *Engine) Status(planID string) (string, error) {
	s, err := e.get(planID)
	if err != nil {
		return "", err
	}
	waves, _ := s.Plan.Waves()
	wave := map[string]int{}
	for i, w := range waves {
		for _, id := range w {
			wave[id] = i + 1
		}
	}
	e.mu.Lock()
	type row struct {
		st Stage
		ss StageState
	}
	var rows []row
	for _, st := range s.Plan.Stages {
		rows = append(rows, row{s.Plan.Resolve(st), *s.Stages[st.ID]})
	}
	header := fmt.Sprintf("plan %s (%s) — %s\nbase %s · proyecto %s", s.ID, map[bool]string{true: "en curso", false: "detenido"}[s.Started],
		s.Summary(), short(s.Base), s.Project)
	final := s.Copy().Final
	handoff := s.Handoff
	steps := s.Plan.FinishSteps()
	e.mu.Unlock()
	var sb strings.Builder
	sb.WriteString(header + "\n\n")
	w := tabwriter.NewWriter(&sb, 0, 4, 2, ' ', 0)
	fmt.Fprintln(w, "STAGE\tWAVE\tSTATUS\tPHASE\tEXEC\tAGENT\tCHECKS\tSESSION")
	for _, r := range rows {
		phase := r.ss.Phase
		if r.ss.Status == Running && r.ss.Session != "" && r.st.Kind == KindTask && r.st.Executor == ExecSession {
			if wst := e.wf.State(r.ss.Session); wst != "" {
				phase = string(wst)
			}
		}
		if r.ss.Error != "" && r.ss.Status != Running {
			phase = r.ss.Error
			if len(phase) > 60 {
				phase = phase[:57] + "..."
			}
		}
		exec := r.st.Executor
		if r.st.Kind == KindCheckpoint {
			exec = "checkpoint"
		}
		fmt.Fprintf(w, "%s\t%d\t%s\t%s\t%s\t%s\t%s\t%s\n", r.st.ID, wave[r.st.ID], r.ss.Status, dash(phase), exec,
			agentLabel(r.st), dash(strings.Join(*r.st.Checks, "+")), dash(r.ss.Session))
	}
	w.Flush()
	if len(final) > 0 {
		fmt.Fprintf(&sb, "\nPasos finales%s:\n", map[bool]string{true: " (sesión " + handoff + ")", false: ""}[handoff != ""])
		for _, f := range final {
			line := fmt.Sprintf("  %-8s %s", f.Name, f.Status)
			if f.Note != "" {
				line += " · " + f.Note
			}
			for _, b := range sortedKeys(f.Merged) {
				line += fmt.Sprintf("\n    %s %s", map[bool]string{true: "✓", false: "·"}[f.Merged[b]], b)
			}
			sb.WriteString(line + "\n")
		}
	} else {
		fmt.Fprintf(&sb, "\nPasos finales: %s\n", dash(strings.Join(steps, " → ")))
	}
	for _, r := range rows {
		if r.ss.Question != "" {
			fmt.Fprintf(&sb, "\n❓ %s: %s\n   bc plan answer %s %s <respuesta>\n", r.st.ID, r.ss.Question, s.ID, r.st.ID)
		}
	}
	return strings.TrimRight(sb.String(), "\n"), nil
}

func sortedKeys(m map[string]bool) []string {
	out := make([]string, 0, len(m))
	for k := range m {
		out = append(out, k)
	}
	sort.Strings(out)
	return out
}

func agentLabel(st Stage) string {
	l := st.Backend
	if st.Model != "" {
		l += "/" + st.Model
	}
	if st.Effort != "" {
		l += " " + st.Effort
	}
	return l
}

func dash(s string) string {
	if s == "" {
		return "-"
	}
	return s
}

func short(sha string) string {
	if len(sha) > 10 {
		return sha[:10]
	}
	return sha
}

// publish sends a human notice (logged) about a plan or stage.
func (e *Engine) publish(s *State, stage, text string) { e.emit(s, stage, text, false) }

func (e *Engine) emit(s *State, stage, text string, echo bool) {
	e.mu.Lock()
	n := Notice{Plan: s.ID, Stage: stage, Text: text, Echo: echo}
	sess := ""
	if st, ok := s.Stages[stage]; ok {
		n.Status, n.Phase, sess = st.Status, st.Phase, st.Session
	}
	e.mu.Unlock()
	b, _ := json.Marshal(n)
	e.host.Publish(events.Event{Time: time.Now(), SessionID: sess, Name: EventName, Payload: b})
}

// event publishes a state change without text.
func (e *Engine) event(s *State, stage, text string) { e.publish(s, stage, text) }

// notice republishes a headless stage's workflow notice so channels (Telegram)
// can approve/reject it by its pseudo-session id.
func (e *Engine) notice(s *State, stage, session, text string, ask bool) {
	label := fmt.Sprintf("[%s/%s] ", s.ID, stage)
	b, _ := json.Marshal(workflow.Notice{Text: label + text, Ask: ask})
	// handle() turns it into a bc.plan event too.
	e.host.Publish(events.Event{Time: time.Now(), SessionID: session, Name: workflow.EventName, Payload: b})
}

// logWriter is a stage's transcript sink: it appends readable text to
// output.log, entries to output.jsonl and broadcasts each entry (a JSON line)
// live. Raw writes become output entries.
type logWriter struct {
	mu          sync.Mutex
	f, jf       *os.File
	e           *Engine
	plan, stage string
}

func (w *logWriter) Emit(x tlog.Entry) {
	line := tlog.Line(x)
	w.mu.Lock()
	_, _ = io.WriteString(w.f, tlog.Text(x))
	_, _ = w.jf.Write(line)
	w.mu.Unlock()
	b, _ := json.Marshal(Notice{Plan: w.plan, Stage: w.stage, Data: string(line)})
	w.e.host.Broadcast(events.Event{Time: time.Now(), Name: OutputEvent, Payload: b})
}

func (w *logWriter) Write(p []byte) (int, error) {
	w.Emit(tlog.Entry{Kind: tlog.KindOutput, Text: string(p)})
	return len(p), nil
}

// Snapshot returns a copy of every plan's state, newest first. Session stages
// that are running report their workflow state as the phase.
func (e *Engine) Snapshot() []State {
	e.mu.Lock()
	out := make([]State, 0, len(e.plans))
	for _, s := range e.plans {
		out = append(out, s.Copy())
	}
	e.mu.Unlock()
	for _, s := range out {
		for _, st := range s.Stages {
			if st.Status == Running && st.Session != "" {
				if wst := e.wf.State(st.Session); wst != "" {
					st.Phase = string(wst)
				}
			}
		}
	}
	sort.Slice(out, func(i, j int) bool { return out[i].Created.After(out[j].Created) })
	return out
}

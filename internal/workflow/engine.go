package workflow

import (
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"log/slog"
	"strings"
	"sync"
	"time"

	"github.com/tomasweigenast/better-code/internal/events"
	"github.com/tomasweigenast/better-code/internal/prompts"
	"github.com/tomasweigenast/better-code/internal/tlog"
)

var errArmed = errors.New("workflow already armed")

// EventName is the bus event the engine publishes for the user.
const EventName = "bc.workflow"

// Notice is the payload of an EventName event.
type Notice struct {
	Text string `json:"text"`
	Ask  bool   `json:"ask,omitempty"` // needs approve/reject
}

// ContextHost is optionally implemented by the Host: the % of the context
// window a session uses (0 when unknown).
type ContextHost interface {
	ContextUsed(id string) float64
}

// Host is what the engine needs from the daemon.
type Host interface {
	Send(id, text string, enter bool) error
	Publish(e events.Event)
	Subscribe() (<-chan events.Event, func())
}

// Delegation is one delegated agent run (review, tests, implement...).
type Delegation struct {
	Role    string
	Brief   string
	Dir     string    // working directory
	Project string    // project root (for per-project backends); defaults to Dir
	Agent   AgentSpec // backend/model/effort; empty uses the role defaults
	Out     io.Writer // optional live output
	Session string    // parent session or headless stage id for workflow checks
	Name    string    // step name shown to the user (defaults to Role)
	Group   int       // workflow steps: group index and fix round
	Round   int
	// Track lists the run in the dashboard even without a parent session.
	Track bool
}

// StepDelegation maps a step to the agent role that runs it: presets use
// their own role, custom steps step (read-only) or step-edit.
func StepDelegation(st Step, brief string) Delegation {
	role := st.Role
	if role == StepCustom {
		role = "step"
		if st.Edits {
			role = "step-edit"
		}
	}
	return Delegation{Role: role, Name: st.Name, Brief: brief, Agent: st.AgentSpec}
}

// CommitHook lets the caller commit after approval instead of Claude. When
// handled is false and prompt is set, prompt replaces the commit prompt.
type CommitHook func() (handled bool, prompt string, err error)

// DelegateFunc runs a delegated agent and returns its answer.
type DelegateFunc func(ctx context.Context, d Delegation) (string, error)

type run struct {
	id, dir string
	q       Queue
	m       *Machine
	// Set by ArmWith (plan stages): the project root, an output log for
	// delegates and a callback when the after-approval steps finish.
	project    string
	out        io.Writer
	onDone     func(error)
	commit     CommitHook
	checkpoint func(Progress)
	ctx        context.Context
	cancel     context.CancelFunc
	actions    sync.WaitGroup
}

// Engine drives armed sessions from hook events.
type Engine struct {
	host     Host
	delegate DelegateFunc
	store    Store
	log      *slog.Logger

	// ClearTimeout is how long to wait for SessionStart(clear) before assuming
	// /clear finished. Settle is the pause before pasting after /clear.
	ClearTimeout time.Duration
	Settle       time.Duration

	mu   sync.Mutex
	runs map[string]*run
	ctx  context.Context
}

func NewEngine(host Host, delegate DelegateFunc, store Store, log *slog.Logger) *Engine {
	return &Engine{
		host: host, delegate: delegate, store: store, log: log,
		ClearTimeout: 8 * time.Second, Settle: time.Second,
		runs: map[string]*run{}, ctx: context.Background(),
	}
}

// Run consumes hook events until ctx is done.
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
			e.Handle(ev)
		}
	}
}

// Arm enables the workflow for a session using the project's stored config.
func (e *Engine) Arm(id, dir string) error {
	cfg, err := e.store.Load(dir)
	if err != nil {
		return err
	}
	e.mu.Lock()
	defer e.mu.Unlock()
	if _, ok := e.runs[id]; ok {
		return fmt.Errorf("%w for %s", errArmed, id)
	}
	ctx, cancel := context.WithCancel(e.ctx)
	e.runs[id] = &run{id: id, dir: dir, q: e.store.Queue(dir), m: NewMachine(cfg), ctx: ctx, cancel: cancel}
	return nil
}

// ArmWith enables the workflow for a session with an explicit config (used by
// plan stages). out receives delegate output; onDone runs when the
// after-approval steps finish or a commit action fails. The optional commit
// hook runs before the commit prompt.
func (e *Engine) ArmWith(id, dir, project string, cfg Config, out io.Writer, onDone func(error), commit CommitHook, checkpoint func(Progress)) error {
	if err := cfg.Validate(); err != nil {
		return err
	}
	e.mu.Lock()
	defer e.mu.Unlock()
	if _, ok := e.runs[id]; ok {
		return fmt.Errorf("%w for %s", errArmed, id)
	}
	ctx, cancel := context.WithCancel(e.ctx)
	e.runs[id] = &run{id: id, dir: dir, q: e.store.Queue(project), m: NewMachine(cfg),
		project: project, out: out, onDone: onDone, commit: commit, checkpoint: checkpoint, ctx: ctx, cancel: cancel}
	return nil
}

// Begin starts prompt in an armed, idle session.
func (e *Engine) Begin(id, prompt string) error {
	return e.Resume(id, prompt, prompt, Progress{})
}

// Resume restores an armed workflow before executing any new actions.
func (e *Engine) Resume(id, prompt, continuation string, progress Progress) error {
	e.mu.Lock()
	r := e.runs[id]
	if r == nil {
		e.mu.Unlock()
		return fmt.Errorf("workflow not armed for %s", id)
	}
	if r.m.State != Idle {
		st := r.m.State
		e.mu.Unlock()
		return fmt.Errorf("session %s is %s, not idle", id, st)
	}
	var acts []Action
	switch {
	case progress.PendingFollowUp():
		acts = r.m.ResumePendingFollowUp(prompt, progress)
	case progress.State == Committing:
		acts = r.m.ResumeCommit(prompt, progress)
	case progress.State == Checking || progress.State == AwaitingApproval:
		acts = r.m.ResumeChecks(prompt, progress)
	default:
		acts = r.m.ResumeWork(prompt, continuation, progress)
	}
	r.saveProgress()
	e.mu.Unlock()
	e.exec(r, acts)
	return nil
}

func (r *run) saveProgress() {
	if r.checkpoint != nil && r.ctx.Err() == nil {
		r.checkpoint(r.m.Progress())
	}
}

// State returns the machine state of a session ("" if not armed).
func (e *Engine) State(id string) State {
	r := e.get(id)
	if r == nil {
		return ""
	}
	return e.state(r)
}

// ReadyInstruction supplies context to Claude for manually entered prompts.
func (e *Engine) ReadyInstruction(id string) string {
	switch e.State(id) {
	case Idle, Running, Fixing, WaitingConfirmation:
		return prompts.Render("workflow.ready", nil)
	default:
		return ""
	}
}

type Approval struct {
	Reason string   `json:"reason,omitempty"`
	After  []string `json:"after,omitempty"`
}

func (e *Engine) Approvals() map[string]Approval {
	e.mu.Lock()
	defer e.mu.Unlock()
	out := map[string]Approval{}
	for id, r := range e.runs {
		if r.ctx.Err() == nil && r.m.State == AwaitingApproval {
			out[id] = Approval{Reason: r.m.Progress().Decision, After: append([]string(nil), r.m.Cfg.AfterApproval...)}
		}
	}
	return out
}

func (e *Engine) CheckDecisions() map[string]string {
	e.mu.Lock()
	defer e.mu.Unlock()
	out := map[string]string{}
	for id, r := range e.runs {
		if r.ctx.Err() == nil && r.m.State == AwaitingChecks {
			out[id] = r.m.checkDecision
		}
	}
	return out
}

// Start arms the session if needed and begins the first queued prompt.
func (e *Engine) Start(id, dir string) (string, error) {
	if err := e.Arm(id, dir); err != nil && !errors.Is(err, errArmed) {
		return "", err
	}
	r := e.get(id)
	if r == nil {
		return "", fmt.Errorf("workflow not armed for %s", id)
	}
	e.mu.Lock()
	idle := r.m.State == Idle
	e.mu.Unlock()
	if !idle {
		return "", fmt.Errorf("session %s is %s, not idle", id, e.state(r))
	}
	e.exec(r, []Action{{Kind: Next}})
	return e.Status(id), nil
}

// Disarm disarms a session.
func (e *Engine) Disarm(id string) {
	e.mu.Lock()
	r := e.runs[id]
	if r != nil {
		r.cancel()
	}
	e.mu.Unlock()
	if r == nil {
		return
	}
	r.actions.Wait()
	e.mu.Lock()
	if e.runs[id] == r {
		delete(e.runs, id)
	}
	e.mu.Unlock()
}

func (e *Engine) enter(r *run) bool {
	e.mu.Lock()
	defer e.mu.Unlock()
	if r.ctx.Err() != nil {
		return false
	}
	r.actions.Add(1)
	return true
}

func (e *Engine) get(id string) *run {
	e.mu.Lock()
	defer e.mu.Unlock()
	r := e.runs[id]
	if r != nil && r.ctx.Err() != nil {
		return nil
	}
	return r
}

func (e *Engine) state(r *run) State {
	e.mu.Lock()
	defer e.mu.Unlock()
	return r.m.State
}

// Status describes the workflow of a session.
func (e *Engine) Status(id string) string {
	r := e.get(id)
	if r == nil {
		return "workflow no armado"
	}
	pending, _ := r.q.List()
	return fmt.Sprintf("workflow: %s, %d en cola", e.state(r), len(pending))
}

// Approve is the user's OK.
func (e *Engine) Approve(id string) error {
	return e.decide(id, func(m *Machine) []Action { return m.Approve() })
}

// Reject sends feedback back to Claude.
func (e *Engine) Reject(id, feedback string) error {
	return e.decide(id, func(m *Machine) []Action { return m.Reject(feedback) })
}

func (e *Engine) DecideChecks(id, decision string, run bool) error {
	r := e.get(id)
	if r == nil {
		return fmt.Errorf("workflow not armed for %s", id)
	}
	e.mu.Lock()
	if r.ctx.Err() != nil {
		e.mu.Unlock()
		return fmt.Errorf("workflow no longer running for %s", id)
	}
	acts, err := r.m.DecideChecks(decision, run)
	if err == nil {
		r.saveProgress()
	}
	e.mu.Unlock()
	e.exec(r, acts)
	return err
}

func (e *Engine) decide(id string, f func(*Machine) []Action) error {
	r := e.get(id)
	if r == nil {
		return fmt.Errorf("workflow not armed for %s", id)
	}
	e.mu.Lock()
	if r.m.State != AwaitingApproval {
		st := r.m.State
		e.mu.Unlock()
		return fmt.Errorf("nothing to decide: workflow is %s", st)
	}
	acts := f(r.m)
	r.saveProgress()
	e.mu.Unlock()
	e.exec(r, acts)
	return nil
}

// Handle reacts to one hook event.
func (e *Engine) Handle(ev events.Event) {
	if ev.Name == EventName {
		return
	}
	r := e.get(ev.SessionID)
	if r == nil {
		return
	}
	var acts []Action
	settle := false
	e.mu.Lock()
	if r.ctx.Err() != nil {
		e.mu.Unlock()
		return
	}
	before := r.m.Progress()
	switch ev.Name {
	case "UserPromptSubmit":
		prompt := ev.Field("prompt")
		fields := strings.Fields(prompt)
		if len(fields) > 0 && fields[0] != "/compact" && fields[0] != "/clear" {
			acts = r.m.Observe(prompt)
		}
	case "Stop":
		acts = r.m.AgentStop(ev.Field("last_assistant_message"))
	case "SessionStart":
		if ev.Field("source") == "clear" {
			acts = e.cleared(r)
			settle = true
		}
	case "SessionEnd":
		if ev.Field("reason") != "clear" {
			r.cancel()
			go e.Disarm(ev.SessionID)
		}
	}
	if r.m.Progress() != before {
		r.saveProgress()
	}
	e.mu.Unlock()
	if settle {
		e.settleAndExec(r, acts)
		return
	}
	e.exec(r, acts)
}

// cleared must be called with e.mu held.
func (e *Engine) cleared(r *run) []Action {
	if r.m.State != Clearing {
		return nil
	}
	return r.m.Cleared()
}

func (e *Engine) notify(r *run, text string, ask bool) {
	b, _ := json.Marshal(Notice{Text: text, Ask: ask})
	e.host.Publish(events.Event{Time: time.Now(), SessionID: r.id, Name: EventName, Payload: b})
}

func (e *Engine) exec(r *run, acts []Action) {
	if len(acts) == 0 || !e.enter(r) {
		return
	}
	defer r.actions.Done()
	compacted := false
	for len(acts) > 0 && r.ctx.Err() == nil {
		a := acts[0]
		acts = acts[1:]
		switch a.Kind {
		case Inject:
			e.mu.Lock()
			committing := r.m.State == Committing
			e.mu.Unlock()
			if committing && r.commit != nil {
				handled, prompt, err := r.commit()
				if err != nil {
					e.fail(r, err)
					return
				}
				if handled {
					e.mu.Lock()
					next := r.m.Stop("")
					e.mu.Unlock()
					acts = append(next, acts...)
					continue
				}
				if prompt != "" {
					a.Text = prompt
				}
			}
			if !committing {
				a.Text = WithReadyInstruction(a.Text)
			}
			if err := e.host.Send(r.id, a.Text, true); err != nil {
				e.fail(r, err)
				return
			}
		case Notify:
			e.notify(r, a.Text, a.Ask)
		case Delegate:
			if !compacted { // the group's delegates come in one batch
				compacted = true
				e.maybeCompact(r)
			}
			if e.enter(r) {
				go e.runDelegate(r, a.Step, a.Text)
			}
		case Done:
			if r.onDone != nil {
				go r.onDone(nil)
			}
		case ClearCtx:
			if err := e.host.Send(r.id, "/clear", true); err != nil {
				e.fail(r, err)
				return
			}
			time.AfterFunc(e.ClearTimeout, func() {
				e.mu.Lock()
				next := e.cleared(r)
				e.mu.Unlock()
				e.settleAndExec(r, next)
			})
		case Next:
			name, text, ok, err := r.q.Pop()
			if err != nil {
				e.fail(r, err)
				return
			}
			e.mu.Lock()
			next := r.m.NextPrompt(text, ok)
			r.saveProgress()
			e.mu.Unlock()
			if ok {
				e.notify(r, "▶️ siguiente prompt: "+name, false)
			}
			acts = append(next, acts...)
		}
	}
}

// maybeCompact sends /compact to the session when its first check group
// starts, if the config asks for it.
func (e *Engine) maybeCompact(r *run) {
	e.mu.Lock()
	cfg, first := r.m.Cfg.Compact, r.m.stage == 0
	var steps []string
	if len(r.m.Cfg.Steps) > 0 {
		for _, g := range r.m.Cfg.Steps {
			for _, s := range g {
				steps = append(steps, s.Name)
			}
		}
	}
	e.mu.Unlock()
	if !first {
		return
	}
	used := 0.0
	if h, ok := e.host.(ContextHost); ok {
		used = h.ContextUsed(r.id)
	}
	if !cfg.AfterSteps && (cfg.Threshold <= 0 || used < float64(cfg.Threshold)) {
		return
	}
	e.notify(r, fmt.Sprintf("🗜 compactando el contexto mientras corren los checks (%.0f%% usado)", used), false)
	if err := e.host.Send(r.id, "/compact "+prompts.Render("workflow.compact", map[string]any{"Steps": stepsLabel(steps)}), true); err != nil {
		e.log.Warn("compact", "session", r.id, "err", err)
	}
}

func (e *Engine) settleAndExec(r *run, acts []Action) {
	if len(acts) == 0 {
		return
	}
	time.Sleep(e.Settle)
	e.exec(r, acts)
}

func (e *Engine) runDelegate(r *run, st Step, brief string) {
	defer r.actions.Done()
	if r.ctx.Err() != nil {
		return
	}
	if r.out != nil {
		tlog.Emit(r.out, tlog.Entry{Kind: tlog.KindPhase, Text: st.Name})
	}
	d := StepDelegation(st, brief)
	d.Dir, d.Project, d.Out, d.Session = r.dir, r.project, r.out, r.id
	e.mu.Lock()
	d.Group, d.Round = r.m.CheckPosition()
	e.mu.Unlock()
	out, err := e.delegate(r.ctx, d)
	e.mu.Lock()
	if r.ctx.Err() != nil {
		e.mu.Unlock()
		return
	}
	acts := r.m.Result(st.Name, out, err)
	r.saveProgress()
	e.mu.Unlock()
	e.exec(r, acts)
}

// fail parks the session as idle instead of looping.
func (e *Engine) fail(r *run, err error) {
	e.log.Warn("workflow", "session", r.id, "err", err)
	e.mu.Lock()
	committing := r.m.State == Committing
	r.m.State = Idle
	e.mu.Unlock()
	e.notify(r, fmt.Sprintf("⚠️ workflow detenido: %v", err), false)
	if committing && r.onDone != nil {
		go r.onDone(err)
	}
}

// States returns the machine state of every armed session.
func (e *Engine) States() map[string]State {
	e.mu.Lock()
	defer e.mu.Unlock()
	out := make(map[string]State, len(e.runs))
	for id, r := range e.runs {
		if r.ctx.Err() == nil {
			out[id] = r.m.State
		}
	}
	return out
}

// stepsLabel names the steps for the compact prompt.
func stepsLabel(steps []string) string {
	if len(steps) == 0 {
		return "los checks"
	}
	return strings.Join(steps, ", ")
}

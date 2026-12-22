// Package daemon runs the background process that owns all sessions.
package daemon

import (
	"bufio"
	"context"
	"crypto/rand"
	"encoding/hex"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"log/slog"
	"net"
	"os"
	"path/filepath"
	"regexp"
	"sort"
	"strings"
	"sync"
	"syscall"
	"time"

	"github.com/tomasweigenast/better-code/internal/agent"
	"github.com/tomasweigenast/better-code/internal/ask"
	"github.com/tomasweigenast/better-code/internal/delegation"
	"github.com/tomasweigenast/better-code/internal/events"
	"github.com/tomasweigenast/better-code/internal/globalcfg"
	"github.com/tomasweigenast/better-code/internal/hooks"
	"github.com/tomasweigenast/better-code/internal/ipc"
	"github.com/tomasweigenast/better-code/internal/live"
	"github.com/tomasweigenast/better-code/internal/memory"
	"github.com/tomasweigenast/better-code/internal/notes"
	"github.com/tomasweigenast/better-code/internal/plan"
	"github.com/tomasweigenast/better-code/internal/session"
	"github.com/tomasweigenast/better-code/internal/tlog"
	"github.com/tomasweigenast/better-code/internal/workflow"
)

type Daemon struct {
	mu       sync.Mutex
	sessions map[string]*session.Session
	log      *slog.Logger
	Bus      *events.Bus
	BCPath   string // path to the bc binary, used to build hook commands
	Engine   *workflow.Engine
	Plans    *plan.Engine
	Store    workflow.Store
	// Delegations tracks `bc delegate` runs reported over IPC.
	Delegations       *delegation.Registry
	memScans          sync.Map // project key -> codebase analysis running
	delegationCancels sync.Map // delegation id -> context.CancelCauseFunc
	waiting           sync.Map // stalled delegation id -> chan *workflow.AgentSpec
	stallNoticed      sync.Map // stage session id -> time of the last stall notice
	// Questions holds what agents ask the user with `bc ask` (shared with
	// the plan engine, which maps them to stages).
	Questions *ask.Registry
	// Notes is the log of `bc note` / `bc result` messages between agents.
	Notes *notes.Store
	// SubmitRetry is how long Send waits for the UserPromptSubmit hook after
	// pressing Enter before pressing it again (a TUI still busy with a long
	// paste can drop the first Enter). 0 disables the retry.
	SubmitRetry time.Duration
	// Live is what each session is doing right now (hooks, status line,
	// transcript, PTY activity).
	Live *live.Tracker

	otelOnce  sync.Once
	otelAddr  string
	claudeIDs sync.Map // Claude session id -> bc session id

	// Memory is the per-project memory (bc memory); mem is its supervised
	// engram process, nil while memory is off. runCtx is Run's context.
	Memory *memory.Service
	mem    *memoryState
	runCtx context.Context

	// Claude is the claude binary (tests replace it with a fake script).
	Claude string
	// saved are the interactive sessions recorded in sessions.json (by bc
	// id); closing is set by Shutdown so their exit does not forget them.
	saved   map[string]*savedSession
	closing bool
}

// submitTries is how many extra Enters Send presses at most.
const submitTries = 3

func New(log *slog.Logger) *Daemon {
	exe, _ := os.Executable()
	d := &Daemon{sessions: map[string]*session.Session{}, saved: map[string]*savedSession{}, Claude: "claude", log: log, Bus: events.NewBus(), BCPath: exe,
		Delegations: delegation.NewRegistry(), SubmitRetry: 3 * time.Second, Live: live.New(nil)}
	d.Store = workflow.Store{Home: ipc.Home()}
	d.Notes = &notes.Store{Dir: filepath.Join(ipc.Home(), "notes")}
	d.Engine = workflow.NewEngine(d, d.delegateAgent, d.Store, log)
	d.Plans = plan.NewEngine(d, d.Engine, d.delegateAgent, d.Store, log)
	d.Plans.HandoffModel = func() string {
		cfg, err := globalcfg.Load()
		if err != nil {
			log.Warn("plan", "handoff model", err)
		}
		return cfg.HandoffModel
	}
	d.Questions = d.Plans.Questions
	d.memoryInit()
	mirror := d.Questions.OnChange
	d.Questions.OnChange = func(q ask.Question) {
		mirror(q)
		d.publishAsk(q)
	}
	return d
}

// Registry loads the global and per-project backends.
func (d *Daemon) Registry(project string) (*agent.Registry, error) {
	return agent.LoadRegistry(filepath.Join(d.Store.Home, "backends.yml"),
		filepath.Join(d.Store.ProjectDir(project), "backends.yml"))
}

// delegateAgent runs a delegated agent on its configured backend.
func (d *Daemon) delegateAgent(ctx context.Context, del workflow.Delegation) (string, error) {
	r, ok := agent.Roles[del.Role]
	if !ok {
		return "", fmt.Errorf("unknown role %q", del.Role)
	}
	project := del.Project
	if project == "" {
		project = del.Dir
	}
	reg, err := d.Registry(project)
	if err != nil {
		return "", err
	}
	be, err := reg.Get(del.Agent.Backend)
	if err != nil {
		return "", err
	}
	name := del.Name
	if name == "" {
		name = del.Role
	}
	req := agent.Request{Role: r, Brief: del.Brief, Dir: del.Dir, Name: name, Backend: be.Name(),
		Model: del.Agent.Model, Effort: del.Agent.Effort, Out: del.Out,
		ACPPolicy: del.Agent.ACPPolicy, ApproveACP: d.approveACP(del, name)}
	start := time.Now()
	// The project's memories go before the brief (not in it, so a handoff
	// does not repeat them).
	req.Context = d.memoryBlock(project, del.Dir, del.Brief, del.Role, del.Session, name)
	finish := func(out string, err error, author string) (string, error) {
		// A check whose bc commands failed (a sandbox blocking the socket)
		// left no notes: bc saves its answer's findings as notes instead.
		if !d.answerNotes(out, del.Dir, name, author, start) {
			out = d.withNotes(out, del.Dir, name, start)
		}
		d.memoryAfterRun(del, del.Role, out, author)
		if err == nil && del.Role == workflow.StepTests && reg.Specs[be.Name()].Transport == "acp" &&
			!workflow.HasTestResult(out) {
			err = fmt.Errorf("ACP tests finished without an explicit result (bc result or RESULTADO)")
		}
		return out, err
	}
	req.OnStall, req.IdleTimeout = stallSettings()
	if del.Session == "" && !del.Track {
		if req.OnStall == agent.StallAsk {
			req.OnStall = agent.StallFallback // nobody to ask: the fallback chain, if any
		}
		out, err := be.Run(ctx, req)
		if del.Role == "implement" {
			return out, err
		}
		return finish(out, err, req.AgentLabel())
	}
	// Show workflow checks as child agents of the session or headless stage.
	info := delegation.Info{ID: "wf-" + newID(), Role: name, Backend: be.Name(),
		Model: del.Agent.Model, Effort: del.Agent.Effort, Dir: del.Dir, Parent: del.Session,
		Brief: delegation.Truncate(del.Brief, delegation.BriefMax), Started: time.Now(), Group: del.Group, Round: del.Round, Stoppable: true}
	d.delegationEvent(delegation.EventName, delegation.Notice{Action: "start", Info: info})
	req.Out = &delegationOut{d: d, id: info.ID, next: del.Out}
	req.ProcessGroup = true
	out, err := d.supervise(ctx, reg, be, req, del, &info)
	if del.Role == "implement" {
		info.Ended, info.OK, info.Answer = time.Now(), err == nil, delegation.Truncate(out, delegation.AnswerMax)
		if err != nil {
			info.Error = err.Error()
		}
		d.delegationEvent(delegation.EventName, delegation.Notice{Action: "end", Info: info})
		return out, err
	}
	out, err = finish(out, err, agentLabel(info.Backend, info.Model))
	info.Ended, info.OK, info.Answer = time.Now(), err == nil, delegation.Truncate(out, delegation.AnswerMax)
	info.Verdict = workflow.Verdict(out, err)
	if err != nil {
		info.Error = err.Error()
	}
	d.delegationEvent(delegation.EventName, delegation.Notice{Action: "end", Info: info})
	return out, err
}

// delegationEvent feeds a bc.delegate(.output) event to the registry and bus,
// like a report from `bc delegate`.
func (d *Daemon) delegationEvent(name string, payload any) {
	b, _ := json.Marshal(payload)
	d.onDelegate(ipc.Request{Event: name, Payload: b})
}

// delegationOut tees a workflow step's output to its delegation entry.
type delegationOut struct {
	d    *Daemon
	id   string
	next io.Writer
}

// Emit sends a transcript entry to the delegation (as a JSON line) and on.
func (w *delegationOut) Emit(e tlog.Entry) {
	w.d.delegationEvent(delegation.OutputEvent, delegation.Chunk{ID: w.id, Data: string(tlog.Line(e))})
	tlog.Emit(w.next, e)
}

func (w *delegationOut) Write(p []byte) (int, error) {
	w.Emit(tlog.Entry{Kind: tlog.KindOutput, Text: string(p)})
	return len(p), nil
}

// Run starts the background workflow and plan engines; it returns when ctx is done.
func (d *Daemon) Run(ctx context.Context) {
	d.runCtx = ctx
	d.Restore()
	if err := d.Plans.Load(); err != nil {
		d.log.Warn("plans", "err", err)
	}
	d.startMemory(ctx)
	go d.Plans.Run(ctx)
	go d.watchLive(ctx)
	d.Engine.Run(ctx)
}

// Broadcast sends an event to subscribers without logging it (live output).
func (d *Daemon) Broadcast(e events.Event) { d.Bus.Publish(e) }

// claudeCommand is the default session command: claude with bc's hooks
// injected (additive to the user's settings).
func (d *Daemon) claudeCommand(o plan.SessionOpts) []string {
	settings := hooks.Settings(d.BCPath)
	// Fullscreen TUI (alternate screen): draws exactly the PTY size, so it
	// renders cleanly in the dashboard's terminal and in bc attach.
	settings["tui"] = "fullscreen"
	sj, _ := json.Marshal(settings)
	cmd := []string{d.Claude, "--settings", string(sj),
		// asking the user never needs a permission prompt
		"--allowedTools", "Bash(bc ask:*)"}
	switch {
	case o.ClaudeID != "" && o.Resume:
		cmd = append(cmd, "--resume", o.ClaudeID)
	case o.ClaudeID != "":
		cmd = append(cmd, "--session-id", o.ClaudeID)
	}
	if o.Name != "" {
		cmd = append(cmd, "--name", o.Name)
	}
	if o.Model != "" {
		cmd = append(cmd, "--model", o.Model)
	}
	if o.Effort != "" {
		cmd = append(cmd, "--effort", o.Effort)
	}
	if o.PermissionMode != "" {
		cmd = append(cmd, "--permission-mode", o.PermissionMode)
	}
	if o.Prompt != "" {
		cmd = append(cmd, o.Prompt)
	}
	return cmd
}

// SessionCommand, if set, replaces claudeCommand for plan stages (tests).
var SessionCommand func(o plan.SessionOpts) []string

// StartSession starts a PTY session for a plan stage.
func (d *Daemon) StartSession(dir string, o plan.SessionOpts, out io.Writer) (string, <-chan struct{}, error) {
	cmd := d.claudeCommand(o)
	if SessionCommand != nil {
		cmd = SessionCommand(o)
	}
	s, err := d.startSession(dir, cmd, startOpts{tee: out, name: o.Name})
	if err != nil {
		return "", nil, err
	}
	return s.ID, s.Done(), nil
}

// startOpts are the optional parts of startSession.
type startOpts struct {
	id         string // reuse this bc id (resume); "" picks a new one
	rows, cols uint16
	tee        io.Writer
	name       string
	save       *savedSession // record in sessions.json so it can be resumed
	resumed    bool
}

func (d *Daemon) startSession(dir string, cmd []string, o startOpts) (*session.Session, error) {
	// Without this, a missing dir surfaces as "fork/exec <claude>: no such
	// file or directory", which blames the binary instead of the dir.
	if fi, err := os.Stat(dir); err != nil || !fi.IsDir() {
		return nil, fmt.Errorf("%s is not a directory", dir)
	}
	id := o.id
	if id == "" {
		id = newID()
	}
	var s *session.Session
	var err error
	env := otelEnv(os.Environ(), d.otelURL(), id)
	if o.tee != nil {
		s, err = session.Start(id, dir, cmd, env, o.rows, o.cols, o.tee)
	} else {
		s, err = session.Start(id, dir, cmd, env, o.rows, o.cols)
	}
	if err != nil {
		return nil, err
	}
	s.Resumed = o.resumed
	s.SetName(o.name)
	d.mu.Lock()
	d.sessions[id] = s
	if o.save != nil {
		o.save.ID, o.save.Dir = id, dir
		d.saved[id] = o.save
		d.persistLocked()
	}
	d.mu.Unlock()
	d.log.Info("session started", "id", id, "dir", dir, "cmd", cmd[0])
	d.publishSession("start", s)
	go func() {
		<-s.Done()
		d.log.Info("session exited", "id", id, "exit", s.Info().Exit)
		d.publishSession("exit", s)
		d.forgetSaved(id)
		d.Questions.Cancel(func(q ask.Question) bool { return q.Session == id })
	}()
	return s, nil
}

// Publish records and broadcasts an event (workflow notices).
func (d *Daemon) Publish(e events.Event) {
	d.appendLog(e)
	d.Bus.Publish(e)
}

func (d *Daemon) sessionDir(id string) (string, error) {
	s, err := d.get(id)
	if err != nil {
		return "", err
	}
	return s.Dir, nil
}

func (d *Daemon) queue(id string) (workflow.Queue, error) {
	dir, err := d.sessionDir(id)
	if err != nil {
		return workflow.Queue{}, err
	}
	return d.Store.Queue(dir), nil
}

func (d *Daemon) WorkflowStart(id string) (string, error) {
	dir, err := d.sessionDir(id)
	if err != nil {
		return "", err
	}
	return d.Engine.Start(id, dir)
}

func (d *Daemon) WorkflowStatus(id string) string { return d.Engine.Status(id) }

// Approve approves a session's workflow, or a headless plan stage by its id.
func (d *Daemon) Approve(id string) error {
	if d.Engine.State(id) == "" {
		if ok, err := d.Plans.DecideSession(id, true, ""); ok {
			return err
		}
	}
	return d.Engine.Approve(id)
}

// Reject rejects a session's workflow, or a headless plan stage by its id.
func (d *Daemon) Reject(id, fb string) error {
	if d.Engine.State(id) == "" {
		if ok, err := d.Plans.DecideSession(id, false, fb); ok {
			return err
		}
	}
	return d.Engine.Reject(id, fb)
}

func (d *Daemon) QueueAdd(id, text string) (string, error) {
	q, err := d.queue(id)
	if err != nil {
		return "", err
	}
	return q.Add(text)
}

func (d *Daemon) QueueList(id string) ([]string, error) {
	q, err := d.queue(id)
	if err != nil {
		return nil, err
	}
	return q.List()
}

func (d *Daemon) workflowOp(req ipc.Request) ipc.Response {
	var msg string
	var err error
	switch req.Action {
	case "start":
		msg, err = d.WorkflowStart(req.ID)
	case "approve":
		err = d.Approve(req.ID)
		msg = "aprobado"
	case "reject":
		err = d.Reject(req.ID, req.Text)
		msg = "rechazado"
	case "run-checks", "skip-checks":
		run := req.Action == "run-checks"
		if ok, decisionErr := d.Plans.DecideChecksSession(req.ID, req.Text, run); ok {
			err = decisionErr
		} else {
			err = d.Engine.DecideChecks(req.ID, req.Text, run)
		}
	case "status":
		msg = d.WorkflowStatus(req.ID)
	case "queue-add":
		msg, err = d.QueueAdd(req.ID, req.Text)
	case "queue-ls":
		var names []string
		if names, err = d.QueueList(req.ID); err == nil {
			msg = strings.Join(names, "\n")
		}
	default:
		err = fmt.Errorf("unknown workflow action %q", req.Action)
	}
	if err != nil {
		return ipc.Response{Error: err.Error()}
	}
	return ipc.Response{OK: true, Message: msg}
}

// Serve listens on the unix socket until ln is closed.
func (d *Daemon) Serve(ln net.Listener) error {
	for {
		c, err := ln.Accept()
		if err != nil {
			if errors.Is(err, net.ErrClosed) {
				return nil
			}
			return err
		}
		go d.handle(c)
	}
}

// Listen creates the unix socket, replacing a stale one but refusing to
// replace a live daemon.
func Listen(path string) (net.Listener, error) {
	if err := os.MkdirAll(ipc.Home(), 0o700); err != nil {
		return nil, err
	}
	if c, err := net.Dial("unix", path); err == nil {
		_ = c.Close()
		return nil, fmt.Errorf("daemon already running (%s)", path)
	}
	_ = os.Remove(path)
	ln, err := net.Listen("unix", path)
	if err != nil {
		return nil, err
	}
	return ln, os.Chmod(path, 0o600)
}

func newID() string {
	b := make([]byte, 3)
	_, _ = rand.Read(b)
	return hex.EncodeToString(b)
}

// get finds a session by id, else by the name of a running session (names
// of exited sessions can be reused, so they only resolve if nothing else does).
func (d *Daemon) get(id string) (*session.Session, error) {
	d.mu.Lock()
	defer d.mu.Unlock()
	if s, ok := d.sessions[id]; ok {
		return s, nil
	}
	var exited *session.Session
	for _, s := range d.sessions {
		if id == "" || s.Name() != id {
			continue
		}
		if s.Info().Running {
			return s, nil
		}
		if exited == nil || s.Started.After(exited.Started) {
			exited = s
		}
	}
	if exited != nil {
		return exited, nil
	}
	return nil, fmt.Errorf("no such session %q", id)
}

var nameRe = regexp.MustCompile(`^[A-Za-z0-9][A-Za-z0-9._-]{0,39}$`)

// checkName validates a session name: a word of letters, digits, '.', '_'
// or '-', not another session's id and not used by another running session.
func (d *Daemon) checkName(self, name string) error {
	if !nameRe.MatchString(name) {
		return fmt.Errorf("invalid session name %q (letters, digits, . _ -; up to 40)", name)
	}
	d.mu.Lock()
	defer d.mu.Unlock()
	for id, s := range d.sessions {
		if id == name {
			return fmt.Errorf("%q is a session id", name)
		}
		if id == self {
			continue
		}
		if s.Name() == name && s.Info().Running {
			return fmt.Errorf("session %s is already named %q", id, name)
		}
	}
	return nil
}

// Rename names a session ("" clears it). Claude's own --name is updated the
// next time the session is resumed.
func (d *Daemon) Rename(id, name string) error {
	s, err := d.get(id)
	if err != nil {
		return err
	}
	if name != "" {
		if err := d.checkName(s.ID, name); err != nil {
			return err
		}
	}
	s.SetName(name)
	d.updateSaved(s.ID, func(r *savedSession) bool { r.Name = name; return true })
	d.publishSession("rename", s)
	return nil
}

// Sessions lists sessions, oldest first.
func (d *Daemon) Sessions() []session.Info {
	d.mu.Lock()
	infos := make([]session.Info, 0, len(d.sessions))
	for _, s := range d.sessions {
		infos = append(infos, s.Info())
	}
	d.mu.Unlock()
	sort.Slice(infos, func(i, j int) bool { return infos[i].Started.Before(infos[j].Started) })
	return infos
}

func (d *Daemon) Send(id, text string, enter bool) error {
	s, err := d.get(id)
	if err != nil {
		return err
	}
	if !enter || d.SubmitRetry <= 0 {
		return s.Paste(text, enter)
	}
	ch, cancel := d.Bus.Subscribe() // before pasting, so the hook is not missed
	if err := s.Paste(text, true); err != nil {
		cancel()
		return err
	}
	go d.confirmSubmit(id, s, ch, cancel)
	return nil
}

// confirmSubmit presses Enter again while the session has not reported
// UserPromptSubmit. An extra Enter on an empty prompt is harmless.
func (d *Daemon) confirmSubmit(id string, s *session.Session, ch <-chan events.Event, cancel func()) {
	defer cancel()
	t := time.NewTimer(d.SubmitRetry)
	defer t.Stop()
	for tries := 0; ; {
		select {
		case ev, ok := <-ch:
			if !ok {
				return
			}
			if ev.SessionID == id && ev.Name == "UserPromptSubmit" {
				return
			}
		case <-s.Done():
			return
		case <-t.C:
			if tries == submitTries {
				d.log.Warn("prompt not submitted", "session", id)
				return
			}
			tries++
			d.log.Info("prompt not submitted yet, pressing Enter again", "session", id, "try", tries)
			if _, err := s.Write([]byte("\r")); err != nil {
				return
			}
			t.Reset(d.SubmitRetry)
		}
	}
}

func (d *Daemon) Raw(id string, b []byte) error {
	s, err := d.get(id)
	if err != nil {
		return err
	}
	_, err = s.Write(b)
	if err == nil {
		d.keySent(id, b)
	}
	return err
}

func (d *Daemon) Kill(id string) error {
	s, err := d.get(id)
	if err != nil {
		return err
	}
	s.Kill()
	return nil
}

func (d *Daemon) Subscribe() (<-chan events.Event, func()) { return d.Bus.Subscribe() }

func reply(c net.Conn, r ipc.Response) {
	b, _ := json.Marshal(r)
	_, _ = c.Write(append(b, '\n'))
}

func fail(c net.Conn, err error) { reply(c, ipc.Response{Error: err.Error()}) }

// Version is the bc version of this daemon (set by main).
var Version = "dev"

func (d *Daemon) handle(c net.Conn) {
	defer c.Close()
	br := bufio.NewReader(c)
	line, err := br.ReadBytes('\n')
	if err != nil {
		return
	}
	var req ipc.Request
	if err := json.Unmarshal(line, &req); err != nil {
		fail(c, err)
		return
	}
	switch req.Op {
	case ipc.OpVersion:
		reply(c, ipc.Response{OK: true, Version: Version, Sessions: d.Sessions()})
	case ipc.OpStop:
		reply(c, ipc.Response{OK: true})
		// Same path as Ctrl-C: Shutdown keeps sessions for the next daemon.
		_ = syscall.Kill(os.Getpid(), syscall.SIGTERM)
	case ipc.OpLs:
		reply(c, ipc.Response{OK: true, Sessions: d.Sessions()})
	case ipc.OpNew:
		id, err := d.NewSession(req.Dir, req.Name, req.Command, req.Rows, req.Cols)
		if err != nil {
			fail(c, err)
			return
		}
		reply(c, ipc.Response{OK: true, ID: id})
	case ipc.OpRename:
		if err := d.Rename(req.ID, req.Name); err != nil {
			fail(c, err)
			return
		}
		reply(c, ipc.Response{OK: true})
	case ipc.OpKill:
		s, err := d.get(req.ID)
		if err != nil {
			fail(c, err)
			return
		}
		s.Kill()
		reply(c, ipc.Response{OK: true})
	case ipc.OpSend:
		s, err := d.get(req.ID)
		if err != nil {
			fail(c, err)
			return
		}
		if err := s.Paste(req.Text, req.Enter); err != nil {
			fail(c, err)
			return
		}
		reply(c, ipc.Response{OK: true})
	case ipc.OpHook:
		d.onHook(req)
		var output []byte
		switch req.Event {
		case "SessionStart":
			// Pinned and recent memories, at start and after a compaction.
			if mem := d.memoryContextFor(req.ID); mem != "" {
				output, _ = json.Marshal(map[string]any{"hookSpecificOutput": map[string]string{
					"hookEventName": "SessionStart", "additionalContext": mem,
				}})
			}
		case "SessionEnd":
			d.memoryAfterSession(req.ID, req.Payload)
		}
		if req.Event == "UserPromptSubmit" {
			if instruction := d.Engine.ReadyInstruction(req.ID); instruction != "" {
				output, _ = json.Marshal(map[string]any{"hookSpecificOutput": map[string]string{
					"hookEventName": "UserPromptSubmit", "additionalContext": instruction,
				}})
			}
		}
		reply(c, ipc.Response{OK: true, Output: output})
	case ipc.OpDelegate:
		if !d.onDelegate(req) {
			fail(c, fmt.Errorf("bad delegate event %q", req.Event))
			return
		}
		reply(c, ipc.Response{OK: true})
	case ipc.OpWorkflow:
		reply(c, d.workflowOp(req))
	case ipc.OpPlan:
		reply(c, d.planOp(req))
	case ipc.OpAgents:
		reply(c, d.agentsOp(req))
	case ipc.OpAsk:
		reply(c, d.askOp(c, br, req))
	case ipc.OpNote:
		reply(c, d.noteOp(req))
	case ipc.OpMemory:
		reply(c, d.memoryOp(req))
	case ipc.OpEvents:
		d.streamEvents(c)
	case ipc.OpAttach:
		s, err := d.get(req.ID)
		if err != nil {
			fail(c, err)
			return
		}
		reply(c, ipc.Response{OK: true, ID: s.ID})
		d.attach(c, br, s, req)
	default:
		fail(c, fmt.Errorf("unknown op %q", req.Op))
	}
}

func (d *Daemon) attach(c net.Conn, br *bufio.Reader, s *session.Session, req ipc.Request) {
	if req.Rows > 0 && req.Cols > 0 {
		_ = s.Resize(req.Rows, req.Cols)
	}
	s.AddAttached(1)
	defer s.AddAttached(-1)
	backlog, out, cancel := s.Subscribe()
	defer cancel()
	if len(backlog) > 0 {
		if err := ipc.WriteFrame(c, ipc.FrameData, backlog); err != nil {
			return
		}
	}
	// client -> pty
	gone := make(chan struct{})
	go func() {
		defer close(gone)
		for {
			typ, p, err := ipc.ReadFrame(br)
			if err != nil {
				return
			}
			switch typ {
			case ipc.FrameData:
				if _, err := s.Write(p); err != nil && !errors.Is(err, io.EOF) {
					return
				}
			case ipc.FrameResize:
				if r, cl, ok := ipc.ParseResize(p); ok {
					_ = s.Resize(r, cl)
				}
			}
		}
	}()
	// pty -> client
	for {
		select {
		case chunk, ok := <-out:
			if !ok {
				_ = ipc.WriteFrame(c, ipc.FrameExit, nil)
				return
			}
			if err := ipc.WriteFrame(c, ipc.FrameData, chunk); err != nil {
				return
			}
		case <-gone:
			return
		}
	}
}

// onHook records and publishes an event reported by a Claude hook. Phase 2
// only observes; later phases return decisions in Response.Output.
func (d *Daemon) onHook(req ipc.Request) {
	payload, publish := d.applyLive(req)
	if !publish {
		return
	}
	e := events.Event{Time: time.Now(), SessionID: req.ID, Name: req.Event, Payload: payload}
	d.log.Info("hook", "session", req.ID, "event", req.Event)
	d.appendLog(e)
	d.Bus.Publish(e)
}

// onDelegate records a `bc delegate` event in the registry and publishes it:
// bc.delegate is logged, bc.delegate.output only broadcast.
func (d *Daemon) onDelegate(req ipc.Request) bool {
	e := events.Event{Time: time.Now(), SessionID: req.ID, Name: req.Event, Payload: req.Payload}
	switch req.Event {
	case delegation.EventName:
		d.Delegations.Apply(e)
		d.Publish(e)
	case delegation.OutputEvent:
		d.Delegations.Apply(e)
		d.Bus.Publish(e)
	default:
		return false
	}
	return true
}

func (d *Daemon) appendLog(e events.Event) {
	f, err := os.OpenFile(filepath.Join(ipc.Home(), "events.jsonl"), os.O_CREATE|os.O_APPEND|os.O_WRONLY, 0o600)
	if err != nil {
		return
	}
	defer f.Close()
	b, _ := json.Marshal(e)
	_, _ = f.Write(append(b, '\n'))
}

func (d *Daemon) streamEvents(c net.Conn) {
	reply(c, ipc.Response{OK: true})
	ch, cancel := d.Bus.Subscribe()
	defer cancel()
	gone := make(chan struct{})
	go func() { _, _ = io.Copy(io.Discard, c); close(gone) }()
	enc := json.NewEncoder(c)
	for {
		select {
		case e, ok := <-ch:
			if !ok || enc.Encode(e) != nil {
				return
			}
		case <-gone:
			return
		}
	}
}

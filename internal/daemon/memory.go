package daemon

import (
	"bufio"
	"bytes"
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"os"
	"path/filepath"
	"regexp"
	"strings"
	"time"

	"github.com/tomasweigenast/better-code/internal/agent"
	"github.com/tomasweigenast/better-code/internal/events"
	"github.com/tomasweigenast/better-code/internal/globalcfg"
	"github.com/tomasweigenast/better-code/internal/ipc"
	"github.com/tomasweigenast/better-code/internal/memory"
	"github.com/tomasweigenast/better-code/internal/workflow"
	"github.com/tomasweigenast/better-code/skills"
)

// MemoryEvent is the bus name of memory events (payload memory.Event).
const MemoryEvent = "bc.memory"

// memoryRunner runs the memory role on the configured backend.
type memoryRunner struct{ d *Daemon }

// Run implements memory.Runner. Recall steps call the claude CLI directly
// (no project context, no hooks, no tools: see memory.Claude). Extraction
// runs the memory role on the configured agent backend.
func (r memoryRunner) Run(ctx context.Context, job memory.Job) (memory.Answer, error) {
	d := r.d
	cfg, err := globalcfg.Load()
	if err != nil {
		return memory.Answer{}, err
	}
	settings := cfg.MemorySettings()
	if job.Timeout > 0 {
		var cancel context.CancelFunc
		ctx, cancel = context.WithTimeout(ctx, job.Timeout)
		defer cancel()
	}
	if job.Recall {
		// Recall always runs on the claude CLI. The configured model applies to
		// it only when the backend is claude; otherwise recall uses haiku, so
		// a model name of another backend never reaches claude.
		c := memory.Claude{Model: recallModel(settings), Dir: memory.RecallDir(ipc.Home())}
		return c.Run(ctx, job.System, job.Prompt)
	}
	reg, err := d.Registry(job.Dir)
	if err != nil {
		return memory.Answer{}, err
	}
	be, err := reg.Get(settings.Backend)
	if err != nil {
		return memory.Answer{}, err
	}
	req := agent.Request{Role: agent.Roles["memory"], Brief: job.Prompt, Dir: job.Dir, Name: "memory",
		Backend: be.Name(), Model: settings.Model, Effort: "low", OnStall: agent.StallFallback}
	if job.Source != (memory.Provenance{}) {
		b, _ := json.Marshal(job.Source)
		req.Env = []string{"BC_MEMORY_SOURCE=" + string(b)}
	}
	text, err := be.Run(ctx, req)
	return memory.Answer{Text: text}, err
}

// recallModel is the model of the recall steps: the configured model when the
// backend is claude, else haiku (see memoryRunner.Run).
func recallModel(m globalcfg.Memory) string {
	if m.Backend != "claude" {
		return "haiku"
	}
	return m.Model
}

// memoryState is what the daemon keeps about the memory engine.
type memoryState struct {
	sup    *memory.Supervisor
	cancel context.CancelFunc
}

// memoryInit creates the memory service. Nothing starts until memory is
// enabled in the global config (startMemory).
func (d *Daemon) memoryInit() {
	d.Memory = memory.NewService(ipc.Home(), d.log)
	d.Memory.Runner = memoryRunner{d: d}
	d.Memory.OnEvent(d.publishMemory)
}

// publishMemory sends a memory event to the bus and the events log.
func (d *Daemon) publishMemory(e memory.Event) {
	b, _ := json.Marshal(e)
	d.Publish(events.Event{Time: e.Time, Name: MemoryEvent, Payload: b})
}

// memoryNotice reports an engine state change as a memory event.
func (d *Daemon) memoryNotice(note string) {
	d.Memory.Notify(memory.Event{Kind: memory.EventEngram, Note: note})
}

// startMemory starts the engine supervisor when memory is enabled.
func (d *Daemon) startMemory(ctx context.Context) {
	d.Memory.SetContext(ctx)
	cfg, err := globalcfg.Load()
	if err != nil {
		d.log.Warn("memory: config", "err", err)
		return
	}
	if !cfg.MemoryOn() {
		return
	}
	s := cfg.MemorySettings()
	d.Memory.ExtractOn, d.Memory.LLM = s.Extract, s.LLMRecall
	if _, err := os.Stat(memory.BinPath(ipc.Home())); err != nil {
		d.log.Warn("memory enabled but engram is not installed: run `bc memory enable`")
		return
	}
	d.memoryStart(ctx)
}

// memoryStart runs the supervisor (once).
func (d *Daemon) memoryStart(ctx context.Context) {
	d.mu.Lock()
	defer d.mu.Unlock()
	if d.mem != nil {
		return
	}
	mctx, cancel := context.WithCancel(ctx)
	sup := &memory.Supervisor{Home: ipc.Home(), Bin: memory.BinPath(ipc.Home()), Log: d.log,
		OnReady: func(e *memory.Engram) {
			if e == nil {
				d.Memory.SetStore(nil)
				return
			}
			d.Memory.SetStore(e)
		},
		OnState: func(st memory.State) {
			note := "running"
			switch {
			case st.Error != "":
				note = "down: " + st.Error
			case !st.Running:
				note = "stopped"
			}
			d.memoryNotice(note)
		}}
	d.mem = &memoryState{sup: sup, cancel: cancel}
	go func() {
		if err := sup.Run(mctx); err != nil {
			d.log.Warn("memory: supervisor", "err", err)
		}
	}()
}

// memoryStop stops the supervisor and drops the engine.
func (d *Daemon) memoryStop() {
	d.mu.Lock()
	m := d.mem
	d.mem = nil
	d.mu.Unlock()
	if m != nil {
		m.cancel()
	}
	d.Memory.SetStore(nil)
}

// MemoryStatus is the memory status shown by `bc memory status` and the dashboard.
type MemoryStatus struct {
	Enabled   bool         `json:"enabled"`
	Installed bool         `json:"installed"`
	Version   string       `json:"version"`
	Binary    string       `json:"binary"`
	Engram    memory.State `json:"engram"`
	Running   bool         `json:"running"`
	Extract   bool         `json:"extract"`
	LLMRecall bool         `json:"llm_recall"`
	Backend   string       `json:"backend"`
	Model     string       `json:"model"`
	// Starting is set when memory is enabled but the engine is not ready yet
	// (it is starting or restarting; searches wait a few seconds for it).
	Starting bool `json:"starting,omitempty"`
	// LLMCostUSD is what the recall and extraction steps reported since the
	// daemon started (only runners that report cost count).
	LLMCostUSD float64 `json:"llm_cost_usd"`
}

// MemoryStatus reports the state of the memory.
func (d *Daemon) MemoryStatus() MemoryStatus {
	cfg, _ := globalcfg.Load()
	s := cfg.MemorySettings()
	st := MemoryStatus{Enabled: cfg.MemoryOn(), Version: memory.EngramVersion, Binary: memory.BinPath(ipc.Home()),
		Extract: s.Extract, LLMRecall: s.LLMRecall, Backend: s.Backend, Model: s.Model}
	if _, err := os.Stat(st.Binary); err == nil {
		st.Installed = true
	}
	d.mu.Lock()
	if d.mem != nil {
		st.Engram = d.mem.sup.State()
	}
	d.mu.Unlock()
	_, err := d.Memory.Engine()
	st.Running = err == nil
	st.Starting = st.Enabled && !st.Running
	st.LLMCostUSD = d.Memory.Spent()
	return st
}

// MemoryEnable installs engram (when missing), records the choice in the
// global config and starts the engine. Nothing is downloaded before this.
func (d *Daemon) MemoryEnable(ctx context.Context) (MemoryStatus, error) {
	if _, err := os.Stat(memory.BinPath(ipc.Home())); err != nil {
		if _, err := memory.Install(ctx, ipc.Home()); err != nil {
			return MemoryStatus{}, err
		}
	}
	cfg, err := globalcfg.Load()
	if err != nil {
		return MemoryStatus{}, err
	}
	m := cfg.MemorySettings()
	m.Enabled = true
	cfg.Memory = &m
	if err := globalcfg.Save(cfg); err != nil {
		return MemoryStatus{}, err
	}
	d.Memory.ExtractOn, d.Memory.LLM = m.Extract, m.LLMRecall
	d.memorySkills()
	d.memoryStart(d.memoryContext())
	// Wait for the engine to answer (a first start takes about 10 s); the
	// daemon keeps serving meanwhile, and the status says "starting" if it is not ready.
	deadline := time.Now().Add(memoryEnableWait)
	for time.Now().Before(deadline) {
		if _, err := d.Memory.Engine(); err == nil {
			break
		}
		select {
		case <-ctx.Done():
			return d.MemoryStatus(), nil
		case <-time.After(200 * time.Millisecond):
		}
	}
	return d.MemoryStatus(), nil
}

// memoryEnableWait bounds how long `bc memory enable` waits for the engine.
const memoryEnableWait = 20 * time.Second

// MemoryConfigArgs are the settings `POST /api/memory/config` may change;
// a field left out keeps its value.
type MemoryConfigArgs struct {
	Extract   *bool   `json:"extract,omitempty"`
	LLMRecall *bool   `json:"llm_recall,omitempty"`
	Backend   *string `json:"backend,omitempty"`
	Model     *string `json:"model,omitempty"`
}

var memoryModel = regexp.MustCompile(`^[A-Za-z0-9][A-Za-z0-9._:/-]{0,63}$`)

// MemoryConfig validates and saves the memory settings (the memory section of
// config.yml; the enabled flag is not changed here). It returns the status.
func (d *Daemon) MemoryConfig(payload json.RawMessage) (MemoryStatus, error) {
	var a MemoryConfigArgs
	dec := json.NewDecoder(bytes.NewReader(payload))
	dec.DisallowUnknownFields()
	if len(payload) == 0 {
		return MemoryStatus{}, errors.New("empty body: send extract, llm_recall, backend or model")
	}
	if err := dec.Decode(&a); err != nil {
		return MemoryStatus{}, fmt.Errorf("invalid body: %v", err)
	}
	if a.Backend != nil {
		reg, err := d.Registry(ipc.Home())
		if err != nil {
			return MemoryStatus{}, err
		}
		if _, err := reg.Get(*a.Backend); err != nil {
			return MemoryStatus{}, fmt.Errorf("unknown backend %q", *a.Backend)
		}
	}
	if a.Model != nil && !memoryModel.MatchString(*a.Model) {
		return MemoryStatus{}, fmt.Errorf("invalid model %q", *a.Model)
	}
	cfg, err := globalcfg.Load()
	if err != nil {
		return MemoryStatus{}, err
	}
	m := cfg.MemorySettings()
	if a.Extract != nil {
		m.Extract = *a.Extract
	}
	if a.LLMRecall != nil {
		m.LLMRecall = *a.LLMRecall
	}
	if a.Backend != nil {
		m.Backend = *a.Backend
	}
	if a.Model != nil {
		m.Model = *a.Model
	}
	enabled := cfg.MemoryOn()
	m.Enabled = enabled
	cfg.Memory = &m
	if err := globalcfg.Save(cfg); err != nil {
		return MemoryStatus{}, err
	}
	d.Memory.ExtractOn, d.Memory.LLM = m.Extract, m.LLMRecall
	return d.MemoryStatus(), nil
}

// memoryContext is the daemon's run context (set at Run), or Background.
func (d *Daemon) memoryContext() context.Context {
	if d.runCtx != nil {
		return d.runCtx
	}
	return context.Background()
}

// memorySkills adds the bc-memory skill to the projects with an open session
// that already use the bc skills. `bc run` does the same for the rest.
func (d *Daemon) memorySkills() {
	roots := map[string]bool{}
	if h, err := os.UserHomeDir(); err == nil {
		roots[h] = true
	}
	for _, s := range d.Sessions() {
		if s.Running && !strings.HasPrefix(s.Dir, ipc.Home()) {
			roots[s.Dir] = true
		}
	}
	for r := range roots {
		up, err := skills.Update(filepath.Join(r, ".claude", "skills"))
		if err != nil {
			d.log.Warn("memory", "skills", r, "err", err)
		} else if len(up) > 0 {
			d.log.Info("memory", "skills", strings.Join(up, ","), "dir", r)
		}
	}
}

// MemoryDisable turns memory off: the engine stops and the config says so.
func (d *Daemon) MemoryDisable() error {
	cfg, err := globalcfg.Load()
	if err != nil {
		return err
	}
	if cfg.Memory != nil {
		cfg.Memory.Enabled = false
		if err := globalcfg.Save(cfg); err != nil {
			return err
		}
	}
	d.memoryStop()
	return nil
}

// memoryProject resolves a caller directory to its memory project.
func memoryProject(dir string) (memory.Project, error) {
	if strings.TrimSpace(dir) == "" {
		return memory.Project{}, fmt.Errorf("no project directory")
	}
	return memory.Resolve(ipc.Home(), dir)
}

// memoryBy is the provenance of a caller: the agent, its stage and plan.
func (d *Daemon) memoryBy(session, dir, role, author string) memory.Provenance {
	p := memory.Provenance{Author: author, Role: role}
	if planID, stage, _, ok := d.Plans.StageAt(dir, session); ok {
		p.Plan, p.Stage = planID, stage
	}
	return p
}

// memoryOp serves `bc memory` (ipc.OpMemory).
func (d *Daemon) memoryOp(req ipc.Request) ipc.Response {
	out, err := d.memoryDo(req)
	if err != nil {
		return ipc.Response{Error: err.Error()}
	}
	b, err := json.Marshal(out)
	if err != nil {
		return ipc.Response{Error: err.Error()}
	}
	return ipc.Response{OK: true, Output: b}
}

// Payloads of the memory operations.
type memoryDraftArgs struct {
	ID       int64                `json:"id,omitempty"`
	Focus    string               `json:"focus,omitempty"` // scan
	Backend  string               `json:"backend,omitempty"`
	Model    string               `json:"model,omitempty"`
	IDs      []string             `json:"ids,omitempty"`
	Type     string               `json:"type,omitempty"`
	Title    string               `json:"title,omitempty"`
	Content  string               `json:"content,omitempty"`
	Topic    string               `json:"topic,omitempty"`
	Query    string               `json:"query,omitempty"`
	Limit    int                  `json:"limit,omitempty"`
	Hard     bool                 `json:"hard,omitempty"`
	Pinned   bool                 `json:"pinned,omitempty"`
	History  bool                 `json:"history,omitempty"`
	Reason   string               `json:"reason,omitempty"`
	Status   string               `json:"status,omitempty"`
	Author   string               `json:"author,omitempty"`
	Source   string               `json:"source,omitempty"`
	Explicit bool                 `json:"explicit,omitempty"`
	Edit     *memory.ProposalEdit `json:"edit,omitempty"`
	Patch    *memory.Patch        `json:"patch,omitempty"`
}

// memoryDo runs one memory operation for the request's project.
func (d *Daemon) memoryDo(req ipc.Request) (any, error) {
	var a memoryDraftArgs
	if len(req.Payload) > 0 {
		if err := json.Unmarshal(req.Payload, &a); err != nil {
			return nil, err
		}
	}
	ctx := context.Background()
	switch req.Action {
	case "status":
		return d.MemoryStatus(), nil
	case "enable":
		return d.MemoryEnable(ctx)
	case "disable":
		return nil, d.MemoryDisable()
	}
	if err := d.memoryUsable(); err != nil {
		return nil, err
	}
	proj, err := memoryProject(req.Dir)
	if err != nil {
		return nil, err
	}
	// The memory role (req.Stage "memory") is exempt from recall and extraction.
	by := d.memoryBy(req.ID, req.Dir, req.Stage, a.Author)
	src := memory.Provenance{}
	if a.Source != "" {
		_ = json.Unmarshal([]byte(a.Source), &src)
	}
	return d.memoryAction(ctx, proj, req.Action, a, by, src)
}

func (d *Daemon) memoryAction(ctx context.Context, proj memory.Project, action string, a memoryDraftArgs, by, src memory.Provenance) (any, error) {
	switch action {
	case "search":
		return d.Memory.Search(ctx, proj, a.Query, memory.SearchOpts{Limit: a.Limit, Explicit: a.Explicit, By: by})
	case "context":
		return d.Memory.Context(ctx, proj, a.Query, by), nil
	case "get":
		return d.Memory.Get(ctx, proj, a.ID, a.History)
	case "ls":
		return d.Memory.List(ctx, proj, a.Limit)
	case "add":
		prov := by
		prov.Source = "cli"
		return d.Memory.Save(ctx, proj, memory.Draft{Type: a.Type, Title: a.Title, Content: a.Content, TopicKey: a.Topic, Prov: prov}, "")
	case "update":
		if a.Patch == nil {
			return nil, fmt.Errorf("nothing to update")
		}
		return d.Memory.Update(ctx, proj, a.ID, *a.Patch)
	case "rm":
		return nil, d.Memory.Delete(ctx, proj, a.ID, a.Hard)
	case "pin":
		return d.Memory.Pin(ctx, proj, a.ID, a.Pinned)
	case "propose":
		prov := src
		if prov.Author == "" {
			prov.Author = by.Author
		}
		if prov.Stage == "" {
			prov.Stage = by.Stage
		}
		if prov.Plan == "" {
			prov.Plan = by.Plan
		}
		if prov.Role == "" {
			prov.Role = by.Role
		}
		prov.Source = "propose"
		p, skipped, err := d.Memory.Propose(ctx, proj, memory.Draft{Type: a.Type, Title: a.Title, Content: a.Content, TopicKey: a.Topic, Prov: prov})
		return map[string]any{"proposal": p, "skipped": skipped}, err
	case "pending":
		return d.Memory.ListProposals(proj, memory.StatusPending)
	case "proposals":
		return d.Memory.ListProposals(proj, a.Status)
	case "edit":
		if a.Edit == nil {
			return nil, fmt.Errorf("nothing to edit")
		}
		if len(a.IDs) != 1 {
			return nil, fmt.Errorf("edit takes one proposal id")
		}
		return d.Memory.EditProposal(proj, a.IDs[0], *a.Edit)
	case "approve":
		return d.Memory.Approve(ctx, proj, a.IDs), nil
	case "reject":
		return d.Memory.Reject(proj, a.IDs, a.Reason)
	case "scan":
		return d.memoryScan(ctx, proj, workflow.AgentSpec{Backend: a.Backend, Model: a.Model}, a.Focus)
	case "activity":
		return d.Memory.Activity(proj, a.Limit), nil
	}
	return nil, fmt.Errorf("unknown memory action %q", action)
}

// memoryRole reports whether role works on the memory itself: it gets no
// recalled context and nothing is extracted from its runs.
func memoryRole(role string) bool { return role == "memory" || role == memoryScanRole }

const memoryScanRole = "memory-scan"

// memoryScan starts an agent that analyzes the project's codebase and proposes
// memories for approval. It runs in the background as a tracked delegation
// (live output, Stop), one at a time per project.
func (d *Daemon) memoryScan(ctx context.Context, proj memory.Project, spec workflow.AgentSpec, focus string) (any, error) {
	if cfg, err := globalcfg.Load(); err != nil {
		return nil, err
	} else if !cfg.MemoryOn() {
		return nil, errors.New("memory is off: turn it on with bc memory enable")
	}
	reg, err := d.Registry(proj.Root)
	if err != nil {
		return nil, err
	}
	be, err := reg.Get(spec.Backend)
	if err != nil {
		return nil, err
	}
	if spec.Model == "" && be.Name() == "claude" {
		spec.Model = agent.Roles[memoryScanRole].Model
	}
	if _, busy := d.memScans.LoadOrStore(proj.Key, true); busy {
		return nil, errors.New("this project is already being analyzed")
	}
	brief := d.Memory.ScanBrief(ctx, proj, focus)
	ev := memory.Event{Kind: memory.EventExtract, Project: proj.Key, Role: memoryScanRole, Author: be.Name() + "/" + spec.Model}
	go func() {
		defer d.memScans.Delete(proj.Key)
		note := func(s string) { ev.Note, ev.Time = s, time.Time{}; d.Memory.Notify(ev) }
		note("start")
		runCtx, cancel := context.WithTimeout(d.memoryContext(), 45*time.Minute)
		defer cancel()
		_, err := d.delegateAgent(runCtx, workflow.Delegation{Role: memoryScanRole, Brief: brief, Dir: proj.Root, Project: proj.Root, Agent: spec, Track: true})
		if err != nil {
			d.log.Warn("memory", "scan", proj.Root, "err", err)
			note("error: " + err.Error())
			return
		}
		note("done")
	}()
	return map[string]any{"started": true, "agent": ev.Author}, nil
}

// memoryContextFor is the block injected at a session's start (and after a
// compaction): pinned and recent memories of its project. "" when off.
func (d *Daemon) memoryContextFor(session string) string {
	if _, err := d.Memory.Engine(); err != nil {
		return ""
	}
	dir, err := d.sessionDir(session)
	if err != nil {
		return ""
	}
	proj, err := memoryProject(dir)
	if err != nil {
		return ""
	}
	ctx, cancel := context.WithTimeout(context.Background(), d.Memory.Policy.SessionTimeout)
	defer cancel()
	return d.Memory.Context(ctx, proj, "", d.memoryBy(session, dir, "", ""))
}

// memoryBlock is the memory context for a headless run (its brief as the
// query). Empty when memory is off or the run is the memory role itself.
func (d *Daemon) memoryBlock(project, dir, brief, role, session, author string) string {
	if memoryRole(role) {
		return ""
	}
	if _, err := d.Memory.Engine(); err != nil {
		return ""
	}
	root := project
	if root == "" {
		root = dir
	}
	proj, err := memoryProject(root)
	if err != nil {
		return ""
	}
	query := brief
	if len(query) > 1000 {
		query = query[:1000]
	}
	ctx, cancel := context.WithTimeout(context.Background(), d.Memory.Policy.AutoTimeout)
	defer cancel()
	by := d.memoryBy(session, dir, role, author)
	return d.Memory.Context(ctx, proj, query, by)
}

// memoryAfterRun extracts memories from a finished headless run.
func (d *Daemon) memoryAfterRun(del workflow.Delegation, role, out, author string) {
	if memoryRole(role) || d.closingNow() {
		return
	}
	root := del.Project
	if root == "" {
		root = del.Dir
	}
	proj, err := memoryProject(root)
	if err != nil {
		return
	}
	by := d.memoryBy(del.Session, del.Dir, role, author)
	if by.Stage == "" {
		by.Stage = del.Name
	}
	d.Memory.Extract(memory.ExtractJob{Project: proj, Dir: root, Source: by, Transcript: out})
}

// closingNow reports whether the daemon is shutting down.
func (d *Daemon) closingNow() bool {
	d.mu.Lock()
	defer d.mu.Unlock()
	return d.closing
}

// memoryAfterSession extracts memories from a session's transcript when the
// session ends (Claude's SessionEnd hook gives the transcript path).
func (d *Daemon) memoryAfterSession(id string, payload []byte) {
	if d.closingNow() {
		return
	}
	var p struct {
		TranscriptPath string `json:"transcript_path"`
	}
	if json.Unmarshal(payload, &p) != nil || p.TranscriptPath == "" {
		return
	}
	dir, err := d.sessionDir(id)
	if err != nil {
		return
	}
	proj, err := memoryProject(dir)
	if err != nil {
		return
	}
	text := transcriptText(p.TranscriptPath, d.Memory.Policy.ExtractChars*4)
	d.Memory.Extract(memory.ExtractJob{Project: proj, Dir: dir,
		Source: d.memoryBy(id, dir, "", ""), Transcript: text})
}

// transcriptText reads the text of a Claude transcript (JSON lines), the
// last max bytes, as "USER:" and "ASSISTANT:" turns.
func transcriptText(path string, max int) string {
	f, err := os.Open(path)
	if err != nil {
		return ""
	}
	defer f.Close()
	if fi, err := f.Stat(); err == nil && fi.Size() > 4<<20 {
		_, _ = f.Seek(fi.Size()-4<<20, io.SeekStart)
	}
	var b strings.Builder
	sc := bufio.NewScanner(f)
	sc.Buffer(make([]byte, 64<<10), 8<<20)
	for sc.Scan() {
		var line struct {
			Type    string `json:"type"`
			Message struct {
				Content json.RawMessage `json:"content"`
			} `json:"message"`
		}
		if json.Unmarshal(sc.Bytes(), &line) != nil || (line.Type != "user" && line.Type != "assistant") {
			continue
		}
		text := messageText(line.Message.Content)
		if text == "" {
			continue
		}
		label := "USUARIO"
		if line.Type == "assistant" {
			label = "AGENTE"
		}
		fmt.Fprintf(&b, "%s: %s\n\n", label, text)
	}
	s := b.String()
	if len(s) > max {
		s = s[len(s)-max:]
	}
	return s
}

// messageText is the text blocks of a message's content.
func messageText(raw json.RawMessage) string {
	var s string
	if json.Unmarshal(raw, &s) == nil {
		return s
	}
	var blocks []struct {
		Type string `json:"type"`
		Text string `json:"text"`
	}
	if json.Unmarshal(raw, &blocks) != nil {
		return ""
	}
	var parts []string
	for _, bl := range blocks {
		if bl.Type == "text" && strings.TrimSpace(bl.Text) != "" {
			parts = append(parts, bl.Text)
		}
	}
	return strings.Join(parts, "\n")
}

// memoryUsable explains why a memory operation cannot run now.
func (d *Daemon) memoryUsable() error {
	cfg, err := globalcfg.Load()
	if err != nil {
		return err
	}
	if !cfg.MemoryOn() {
		return fmt.Errorf("la memoria está desactivada: `bc memory enable`")
	}
	if _, err := d.Memory.Engine(); err != nil {
		return fmt.Errorf("la memoria no responde (engram se está reiniciando o no corre): `bc memory status`")
	}
	return nil
}

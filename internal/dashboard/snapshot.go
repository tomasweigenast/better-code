package dashboard

import (
	"os/exec"
	"path/filepath"
	"sort"
	"strings"
	"sync"
	"time"

	"github.com/tomasweigenast/better-code/internal/ask"
	"github.com/tomasweigenast/better-code/internal/delegation"
	"github.com/tomasweigenast/better-code/internal/live"
	"github.com/tomasweigenast/better-code/internal/plan"
	"github.com/tomasweigenast/better-code/internal/session"
	"github.com/tomasweigenast/better-code/internal/workflow"
)

// Agent kinds.
const (
	KindSession  = "session"  // a PTY session started by the user
	KindStage    = "stage"    // a PTY session running a plan stage
	KindHeadless = "headless" // a headless plan stage (backend run, no PTY)
	KindDelegate = "delegate" // a `bc delegate` run launched from a session
)

// Agent is one running (or finished) agent in a project.
type Agent struct {
	ID       string             `json:"id"`
	Name     string             `json:"name,omitempty"`    // session name (bc run --name, rename)
	Resumed  bool               `json:"resumed,omitempty"` // brought back by a restarted daemon
	Kind     string             `json:"kind"`
	Dir      string             `json:"dir"`
	Command  []string           `json:"command,omitempty"`
	Started  time.Time          `json:"started"`
	Running  bool               `json:"running"`
	Exit     int                `json:"exit"`
	Rows     uint16             `json:"rows,omitempty"`
	Cols     uint16             `json:"cols,omitempty"`
	Output   uint64             `json:"output"` // bytes of output so far (activity traces)
	Approval *workflow.Approval `json:"approval,omitempty"`
	Workflow string             `json:"workflow,omitempty"` // workflow machine state
	Plan     string             `json:"plan,omitempty"`
	Stage    string             `json:"stage,omitempty"`
	Title    string             `json:"title,omitempty"`
	Status   string             `json:"status,omitempty"` // plan stage status
	Phase    string             `json:"phase,omitempty"`
	Backend  string             `json:"backend,omitempty"`
	Model    string             `json:"model,omitempty"`
	// Delegations only (kind "delegate").
	Parent    string `json:"parent,omitempty"` // session that launched it
	Role      string `json:"role,omitempty"`
	Stoppable bool   `json:"stoppable,omitempty"`
	// Waiting: the agent stalled and waits for the user to pick another one.
	Waiting  string    `json:"waiting,omitempty"`
	Switches []string  `json:"switches,omitempty"`
	Effort   string    `json:"effort,omitempty"`
	Brief    string    `json:"brief,omitempty"`
	Answer   string    `json:"answer,omitempty"`
	Error    string    `json:"error,omitempty"`
	Ended    time.Time `json:"ended,omitzero"`
	// Workflow steps: group, fix round and verdict (ok|fix|fail).
	Group   int    `json:"group,omitempty"`
	Round   int    `json:"round,omitempty"`
	Verdict string `json:"verdict,omitempty"`
	// Attached counts bc attach terminals; the dashboard only resizes the
	// PTY to its panel when there are none.
	Attached int `json:"attached,omitempty"`
	// Prompt is what a plan stage's agent was asked.
	Prompt string `json:"prompt,omitempty"`
	// CheckDecision identifies the turn waiting for a choice about checks.
	CheckDecision string `json:"check_decision,omitempty"`
	// Ask is a pending `bc ask` from this agent.
	Ask *ask.Question `json:"ask,omitempty"`
	// Live is what the session is doing right now (state, current tool,
	// pending permission, context, cost, todos, diff).
	Live *live.Session `json:"live,omitempty"`
}

// StageView is a plan stage for the pipeline view.
type StageView struct {
	ID        string        `json:"id"`
	Title     string        `json:"title,omitempty"`
	Kind      string        `json:"kind"`
	Executor  string        `json:"executor"`
	Backend   string        `json:"backend,omitempty"`
	Model     string        `json:"model,omitempty"`
	DependsOn []string      `json:"depends_on,omitempty"`
	Status    string        `json:"status"`
	Phase     string        `json:"phase,omitempty"`
	Session   string        `json:"session,omitempty"`
	Error     string        `json:"error,omitempty"`
	Started   time.Time     `json:"started,omitzero"`
	Ended     time.Time     `json:"ended,omitzero"`
	Attempts  int           `json:"attempts,omitempty"`
	Question  string        `json:"question,omitempty"` // pending question for the user
	Ask       *ask.Question `json:"ask,omitempty"`      // the full pending question (options)
	// What the stage's agent is asked (the checkpoint brief for checkpoints)
	// and its editable options (resolved against the plan defaults).
	Prompt         string   `json:"prompt,omitempty"`
	Worktree       string   `json:"worktree,omitempty"`
	Effort         string   `json:"effort,omitempty"`
	PermissionMode string   `json:"permission_mode,omitempty"`
	TestsBy        string   `json:"tests_by,omitempty"`
	Checks         []string `json:"checks"`
	// Steps run after each turn: groups in series, steps of a group in parallel.
	Steps        []workflow.Group `json:"steps"`
	StepSettings []workflow.Group `json:"step_settings"`
	OnDone       string           `json:"on_done,omitempty"`
	MaxRounds    int              `json:"max_rounds"`
	// Compact is the stage's (or plan default's) compact setting; nil = project's.
	Compact *workflow.Compact `json:"compact,omitempty"`
	// Live is the stage session's live state.
	Live *live.Session `json:"live,omitempty"`
	// Commits are the stage branch's own commits ("sha subject").
	Commits []string `json:"commits,omitempty"`
}

// PlanView is a plan and its stages.
type CheckCounts struct {
	Inherited int `json:"inherited"`
	Explicit  int `json:"explicit"`
}

type PlanView struct {
	CheckAgents   map[string]workflow.AgentSpec `json:"check_agents,omitempty"`
	PendingChecks map[string]CheckCounts        `json:"pending_checks"`
	ID            string                        `json:"id"`
	Title         string                        `json:"title,omitempty"`
	Description   string                        `json:"description,omitempty"`
	// OnDone is the plan default (ask: confirm before moving on from every stage).
	OnDone   string      `json:"on_done,omitempty"`
	Created  time.Time   `json:"created"`
	Started  bool        `json:"started"`
	Complete bool        `json:"complete"`
	Active   bool        `json:"active"`
	Summary  string      `json:"summary"`
	Base     string      `json:"base"`
	Stages   []StageView `json:"stages"`
	// Cost is the sum of the stage sessions' costs (USD) bc knows of.
	Cost        float64 `json:"cost,omitempty"` // MaxParallel is how many stages may run at once (effective value).
	MaxParallel int     `json:"max_parallel"`
	// Defaults are the plan defaults as written (unset fields empty).
	Defaults plan.Opts `json:"defaults"`
	// FinishCfg are the configured finish steps (commit, merge, tests, push,
	// pr, clean); Finish their progress once every stage is done (handoff
	// first), Handoff the session that got them. Finished: stages and
	// finish steps all done. MergeBranch / PRBase as set in the plan.
	FinishCfg   []string          `json:"finish_cfg"`
	Finish      []plan.FinishStep `json:"finish"`
	Handoff     string            `json:"handoff,omitempty"`
	MainSession string            `json:"main_session,omitempty"` // gets the finish steps
	Finished    bool              `json:"finished"`
	MergeBranch string            `json:"merge_branch,omitempty"`
	PRBase      string            `json:"pr_base,omitempty"`
}

// Project groups the agents and plans of one repository.
type Project struct {
	Root   string     `json:"root"`
	Name   string     `json:"name"`
	Active bool       `json:"active"`
	Agents []Agent    `json:"agents"`
	Plans  []PlanView `json:"plans"`
	// Questions are the project's pending `bc ask` questions (plan stage
	// questions also show on their stage).
	Questions []ask.Question `json:"questions"`
	// MemoryPending counts the memory proposals waiting for approval.
	MemoryPending int `json:"memory_pending,omitempty"`
}

// Snapshot is the whole dashboard state.
type Snapshot struct {
	Time     time.Time `json:"time"`
	Projects []Project `json:"projects"`
	// MemoryPending is the pending memory proposals per project root (all
	// projects with memory, not only those with sessions).
	MemoryPending map[string]int `json:"memory_pending,omitempty"`
}

// rootFinder maps a directory to its repository root (cached).
type rootFinder struct {
	mu    sync.Mutex
	cache map[string]string
	find  func(dir string) string
}

func newRootFinder(find func(string) string) *rootFinder {
	if find == nil {
		find = gitRoot
	}
	return &rootFinder{cache: map[string]string{}, find: find}
}

func (r *rootFinder) root(dir string) string {
	r.mu.Lock()
	defer r.mu.Unlock()
	if v, ok := r.cache[dir]; ok {
		return v
	}
	// One project per repository: the same repo reached through a symlink
	// (/tmp/x and /private/tmp/x) is the same project. Memory uses the same
	// physical path (memory.Resolve), so the two agree.
	v := physicalDir(r.find(dir))
	r.cache[dir] = v
	return v
}

// physicalDir is dir with symlinks resolved (dir itself when it cannot be).
func physicalDir(dir string) string {
	if dir == "" {
		return dir
	}
	if r, err := filepath.EvalSymlinks(dir); err == nil {
		return r
	}
	return dir
}

// gitRoot is the repository root of dir, or dir itself outside a repo.
func gitRoot(dir string) string {
	out, err := exec.Command("git", "-C", dir, "rev-parse", "--show-toplevel").Output()
	if err != nil {
		return filepath.Clean(dir)
	}
	return strings.TrimSpace(string(out))
}

// build groups sessions, plans and workflow states by project.
func build(sessions []session.Info, plans []plan.State, wf map[string]workflow.State, root func(string) string, headlessOut func(plan, stage string) uint64, delegations []delegation.Info, questions []ask.Question, lives map[string]live.Session) Snapshot {
	liveOf := func(id string) *live.Session {
		if l, ok := lives[id]; ok && id != "" {
			return &l
		}
		return nil
	}
	projects := map[string]*Project{}
	get := func(r string) *Project {
		p, ok := projects[r]
		if !ok {
			p = &Project{Root: r, Name: filepath.Base(r), Agents: []Agent{}, Plans: []PlanView{}, Questions: []ask.Question{}}
			projects[r] = p
		}
		return p
	}
	type stageRef struct {
		plan  *plan.State
		stage plan.Stage
		st    *plan.StageState
	}
	bySession := map[string]stageRef{}
	for i := range plans {
		s := &plans[i]
		pv := PlanView{ID: s.ID, Title: s.Plan.Title, Description: s.Plan.Description, OnDone: s.Plan.Defaults.OnDone, Created: s.Created, Started: s.Started, Complete: s.Complete(),
			Summary: s.Summary(), Base: s.Base, Stages: []StageView{}, MaxParallel: s.Plan.Parallel(), Defaults: s.Plan.Defaults, CheckAgents: s.Plan.CheckAgents, PendingChecks: map[string]CheckCounts{},
			FinishCfg: s.Plan.FinishSteps(), Finish: s.Final, Handoff: s.Handoff, MainSession: s.MainSession, MergeBranch: s.Plan.Merge.Branch, PRBase: s.Plan.Merge.PRBase}
		if pv.FinishCfg == nil {
			pv.FinishCfg = []string{}
		}
		if pv.Finish == nil {
			pv.Finish = []plan.FinishStep{}
		}
		pv.Finished = s.Finished() || (pv.Complete && len(s.Final) == 0 && s.MergeSent)
		pv.Active = s.Started && !pv.Complete || (pv.Complete && len(s.Final) > 0 && !pv.Finished)
		for _, raw := range s.Plan.Stages {
			st := s.Plan.Resolve(raw)
			ss := s.Stages[st.ID]
			if ss == nil {
				continue
			}
			stepSettings := s.Plan.StepGroups(raw)
			if ss.Status == plan.Pending {
				for _, group := range stepSettings {
					for _, step := range group {
						if step.Role == workflow.StepCustom {
							continue
						}
						count := pv.PendingChecks[step.Role]
						if step.AgentSpec == (workflow.AgentSpec{}) {
							count.Inherited++
						} else {
							count.Explicit++
						}
						pv.PendingChecks[step.Role] = count
					}
				}
			}
			kind := st.Kind
			if kind == "" {
				kind = plan.KindTask
			}
			pv.Stages = append(pv.Stages, StageView{ID: st.ID, Title: st.Title, Kind: kind, Executor: st.Executor,
				Backend: st.Backend, Model: st.Model, DependsOn: st.DependsOn, Status: string(ss.Status), Phase: ss.Phase,
				Session: ss.Session, Error: ss.Error, Started: ss.Started, Ended: ss.Ended, Attempts: ss.Attempts, Question: ss.Question,
				Prompt: stagePrompt(s, st), Worktree: ss.Worktree, Effort: st.Effort, PermissionMode: st.PermissionMode, TestsBy: st.TestsBy, Checks: derefStrings(st.Checks), Steps: derefGroups(st.Steps), StepSettings: stepSettings,
				OnDone: st.OnDone, MaxRounds: derefInt(st.MaxRounds), Compact: st.Compact, Live: liveOf(ss.Session), Commits: ss.Commits})
			if l := liveOf(ss.Session); l != nil {
				pv.Cost += l.Cost
			}
			if ss.Session != "" {
				bySession[ss.Session] = stageRef{plan: s, stage: st, st: ss}
			} else if ss.Status == plan.Running {
				// Still preparing (merging its dependencies, maybe waiting
				// for an answer): no session yet, but it has a log.
				bySession[PrepID(s.ID, st.ID)] = stageRef{plan: s, stage: st, st: ss}
			}
		}
		p := get(s.Project)
		p.Plans = append(p.Plans, pv)
		p.Active = p.Active || pv.Active
	}
	seen := map[string]bool{}
	sessionRoot := map[string]string{}
	for _, si := range sessions {
		seen[si.ID] = true
		a := Agent{ID: si.ID, Name: si.Name, Resumed: si.Resumed, Kind: KindSession, Dir: si.Dir, Command: si.Command, Started: si.Started,
			Running: si.Running, Exit: si.Exit, Rows: si.Rows, Cols: si.Cols, Output: si.Output, Workflow: string(wf[si.ID]),
			Attached: si.Attached, Live: liveOf(si.ID)}
		r := ""
		if ref, ok := bySession[si.ID]; ok {
			a.Kind = KindStage
			fillStage(&a, ref.plan, ref.stage, ref.st)
			r = ref.plan.Project
		} else {
			r = root(si.Dir)
		}
		sessionRoot[si.ID] = r
		p := get(r)
		p.Agents = append(p.Agents, a)
		p.Active = p.Active || a.Running
	}
	// Delegations sit in their parent session's project (else the dir's repo).
	for _, d := range delegations {
		r, ok := sessionRoot[d.Parent]
		if !ok {
			if ref, found := bySession[d.Parent]; found {
				r = ref.plan.Project
			} else {
				r = root(d.Dir)
			}
		}
		a := Agent{ID: d.ID, Kind: KindDelegate, Dir: d.Dir, Started: d.Started, Running: d.Running, Output: d.Output,
			Backend: d.Backend, Model: d.Model, Parent: d.Parent, Role: d.Role, Effort: d.Effort, Brief: d.Brief,
			Answer: d.Answer, Error: d.Error, Ended: d.Ended, Group: d.Group, Round: d.Round, Verdict: d.Verdict, Stoppable: d.Stoppable && d.Running,
			Waiting: d.Waiting, Switches: d.Switches}
		if !d.Running && !d.OK {
			a.Exit = 1
		}
		p := get(r)
		p.Agents = append(p.Agents, a)
		p.Active = p.Active || a.Running
	}
	// Headless stages have a pseudo-session id and no PTY.
	for id, ref := range bySession {
		if seen[id] {
			continue
		}
		if ref.st.Session != "" && ref.stage.Executor != plan.ExecHeadless && ref.stage.Kind != plan.KindCheckpoint {
			continue // a session stage whose PTY is gone (daemon restarted)
		}
		a := Agent{ID: id, Kind: KindHeadless, Dir: ref.st.Worktree, Started: ref.st.Started,
			Running: ref.st.Status == plan.Running, Output: headlessOut(ref.plan.ID, ref.stage.ID)}
		if ref.st.Status == plan.Failed {
			a.Exit = 1
		}
		fillStage(&a, ref.plan, ref.stage, ref.st)
		p := get(ref.plan.Project)
		p.Agents = append(p.Agents, a)
		p.Active = p.Active || a.Running
	}
	// Questions: on their agent (session, or plan stage), and the ones not
	// tied to a stage listed on their project.
	for _, q := range questions {
		q := q
		for _, p := range projects {
			for i := range p.Agents {
				a := &p.Agents[i]
				if a.Ask != nil {
					continue
				}
				if (q.Plan != "" && a.Plan == q.Plan && a.Stage == q.Stage) || (q.Plan == "" && q.Session != "" && a.ID == q.Session) {
					a.Ask = &q
				}
			}
			for j := range p.Plans {
				if p.Plans[j].ID != q.Plan {
					continue
				}
				for k := range p.Plans[j].Stages {
					if sv := &p.Plans[j].Stages[k]; sv.ID == q.Stage && sv.Ask == nil {
						sv.Ask, sv.Question = &q, q.Text
					}
				}
			}
		}
		r, ok := sessionRoot[q.Session]
		if q.Project != "" {
			r, ok = q.Project, true
		}
		if !ok {
			r = root(q.Dir)
		}
		p := get(r)
		p.Questions = append(p.Questions, q)
		p.Active = true
	}
	snap := Snapshot{Time: time.Now(), Projects: make([]Project, 0, len(projects))}
	for _, p := range projects {
		sort.Slice(p.Agents, func(i, j int) bool { return p.Agents[i].Started.Before(p.Agents[j].Started) })
		snap.Projects = append(snap.Projects, *p)
	}
	sort.Slice(snap.Projects, func(i, j int) bool {
		a, b := snap.Projects[i], snap.Projects[j]
		if a.Active != b.Active {
			return a.Active
		}
		return a.Name < b.Name
	})
	return snap
}

// PrepID is the agent id of a stage that has no session yet.
func PrepID(planID, stage string) string { return planID + ":" + stage }

func stagePrompt(s *plan.State, st plan.Stage) string {
	if st.Kind == plan.KindCheckpoint {
		return plan.CheckpointBrief(s, st)
	}
	return st.Prompt
}

func derefGroups(p *[]workflow.Group) []workflow.Group {
	if p == nil {
		return []workflow.Group{}
	}
	return *p
}

func derefStrings(p *[]string) []string {
	if p == nil {
		return []string{}
	}
	return *p
}

func derefInt(p *int) int {
	if p == nil {
		return 0
	}
	return *p
}

func fillStage(a *Agent, s *plan.State, st plan.Stage, ss *plan.StageState) {
	a.Plan, a.Stage, a.Title = s.ID, st.ID, st.Title
	a.Prompt = stagePrompt(s, st)
	a.Status, a.Phase = string(ss.Status), ss.Phase
	a.Backend, a.Model = st.Backend, st.Model
	if a.Kind == KindHeadless && ss.Phase == string(workflow.AwaitingChecks) && ss.Progress != nil {
		a.CheckDecision = ss.Progress.CheckDecision
	}
	if ss.Phase == string(workflow.AwaitingApproval) {
		approval := workflow.Approval{}
		if ss.Progress != nil {
			approval.Reason = ss.Progress.Decision
		}
		if s.Plan.Has(plan.FinishCommit) {
			approval.After = []string{plan.FinishCommit}
		}
		a.Approval = &approval
	}
}

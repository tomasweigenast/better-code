package plan

import (
	"encoding/json"
	"fmt"
	"os"
	"path/filepath"
	"sort"
	"strings"
	"time"

	"github.com/tomasweigenast/better-code/internal/workflow"
)

// Status of a stage.
type Status string

const (
	Pending     Status = "pending"
	Running     Status = "running"
	Done        Status = "done"
	Failed      Status = "failed"
	Blocked     Status = "blocked"     // a dependency failed or was cancelled
	Interrupted Status = "interrupted" // the agent or daemon stopped while the stage ran
	Cancelled   Status = "cancelled"
)

// StageState is the runtime state of one stage.
type StageState struct {
	Status     Status             `json:"status"`
	Phase      string             `json:"phase,omitempty"`   // e.g. implementing, review, awaiting_approval
	Session    string             `json:"session,omitempty"` // PTY session id, or the headless pseudo-id
	Branch     string             `json:"branch,omitempty"`
	Worktree   string             `json:"worktree,omitempty"`
	Started    time.Time          `json:"started,omitempty"`
	Ended      time.Time          `json:"ended,omitempty"`
	Error      string             `json:"error,omitempty"`
	Attempts   int                `json:"attempts,omitempty"`
	ClaudeID   string             `json:"claude_id,omitempty"`
	Progress   *workflow.Progress `json:"workflow_progress,omitempty"`
	CommitBase string             `json:"commit_base,omitempty"`
	// Question is a pending question for the user (merge conflict resolver).
	Question string `json:"question,omitempty"`
	// Commits are the stage branch's commits ("sha subject"), oldest first.
	Commits []string `json:"commits,omitempty"`
}

// Finish step statuses.
const (
	StepPending = "pending" // not handed off yet
	StepSent    = "sent"    // asked to the main session
	StepDone    = "done"
	StepFailed  = "failed"
	StepSkipped = "skipped"
)

// StepHandoff is the first finish step: sending the work to the main session.
const StepHandoff = "handoff"

// FinishStep is the progress of one step after every stage is done.
type FinishStep struct {
	Name   string `json:"name"`
	Status string `json:"status"`
	Note   string `json:"note,omitempty"` // error, summary, PR url
	// Merged (merge step) tells, per stage branch, whether git sees it in
	// the main checkout's HEAD.
	Merged  map[string]bool `json:"merged,omitempty"`
	Updated time.Time       `json:"updated,omitzero"`
}

// State is a submitted plan and its progress. It is persisted as state.json.
type State struct {
	ID          string                 `json:"id"`
	Project     string                 `json:"project"`
	Base        string                 `json:"base"` // resolved commit
	MainSession string                 `json:"main_session,omitempty"`
	Plan        *Plan                  `json:"plan"`
	Stages      map[string]*StageState `json:"stages"`
	Created     time.Time              `json:"created"`
	Started     bool                   `json:"started"`
	MergeSent   bool                   `json:"merge_sent,omitempty"`
	// Finish is the progress of the steps after the stages (handoff first).
	Final []FinishStep `json:"finish,omitempty"`
	// Handoff is the session that received the finish steps.
	Handoff string `json:"handoff,omitempty"`
	// HandoffAuto: bc opened that session, and closes it once they are done.
	HandoffAuto bool `json:"handoff_auto,omitempty"`

	path string // state.json; "" disables Save
}

// NewState prepares a state with every stage pending.
func NewState(id, project, base string, p *Plan) *State {
	s := &State{ID: id, Project: project, Base: base, Plan: p, Stages: map[string]*StageState{}, Created: time.Now()}
	for _, st := range p.Stages {
		s.Stages[st.ID] = &StageState{Status: Pending, Branch: BranchName(id, st.ID)}
	}
	return s
}

// BranchName is the git branch of a stage.
func BranchName(planID, stage string) string { return "bc/" + planID + "/" + stage }

// Ready returns the pending stages whose dependencies are done, in plan
// order, limited so that at most max_parallel stages run.
func (s *State) Ready() []string {
	if !s.Started {
		return nil
	}
	running := 0
	for _, st := range s.Stages {
		if st.Status == Running {
			running++
		}
	}
	var out []string
	for _, st := range s.Plan.Stages {
		if running+len(out) >= s.Plan.Parallel() {
			break
		}
		if s.Stages[st.ID].Status != Pending {
			continue
		}
		ok := true
		for _, d := range st.DependsOn {
			if s.Stages[d].Status != Done {
				ok = false
				break
			}
		}
		if ok {
			out = append(out, st.ID)
		}
	}
	return out
}

// dependents returns every stage that transitively depends on id.
func (s *State) dependents(id string) []string {
	var out []string
	seen := map[string]bool{}
	var walk func(string)
	walk = func(id string) {
		for _, st := range s.Plan.Stages {
			if seen[st.ID] {
				continue
			}
			for _, d := range st.DependsOn {
				if d == id {
					seen[st.ID] = true
					out = append(out, st.ID)
					walk(st.ID)
					break
				}
			}
		}
	}
	walk(id)
	return out
}

// Begin marks a stage running.
func (s *State) Begin(id string) {
	st := s.Stages[id]
	st.Status, st.Phase, st.Error = Running, "", ""
	st.Started, st.Ended = time.Now(), time.Time{}
	st.Attempts++
}

// Finish marks a stage done or failed. A failure blocks its dependents.
func (s *State) Finish(id string, err error) {
	st := s.Stages[id]
	st.Ended, st.Phase = time.Now(), ""
	if err == nil {
		st.Status = Done
		return
	}
	st.Status, st.Error = Failed, err.Error()
	s.block(id)
}

func (s *State) block(id string) {
	for _, d := range s.dependents(id) {
		if ds := s.Stages[d]; ds.Status == Pending {
			ds.Status, ds.Error = Blocked, "depende de "+id
		}
	}
}

// Retry puts a failed, interrupted, cancelled or blocked stage back to
// pending, and unblocks its dependents.
func (s *State) Retry(id string) error {
	st, ok := s.Stages[id]
	if !ok {
		return fmt.Errorf("no stage %q", id)
	}
	switch st.Status {
	case Failed, Interrupted, Cancelled, Blocked:
	default:
		return fmt.Errorf("stage %s is %s", id, st.Status)
	}
	st.Status, st.Error, st.Phase = Pending, "", ""
	for _, d := range s.dependents(id) {
		if ds := s.Stages[d]; ds.Status == Blocked {
			ds.Status, ds.Error = Pending, ""
		}
	}
	s.Started = true
	return nil
}

// Interrupt marks running stages interrupted (daemon restart).
func (s *State) Interrupt() {
	for id, st := range s.Stages {
		if st.Status == Running {
			st.Status, st.Error = Interrupted, "el daemon se detuvo"
			st.Ended = time.Now()
			s.block(id)
		}
	}
}

// Complete reports whether every stage is done.
func (s *State) Complete() bool {
	for _, st := range s.Stages {
		if st.Status != Done {
			return false
		}
	}
	return true
}

// Idle reports whether nothing runs and nothing can start.
func (s *State) Idle() bool {
	for _, st := range s.Stages {
		if st.Status == Running {
			return false
		}
	}
	return len(s.Ready()) == 0
}

// Summary counts stages by status, e.g. "2 done, 1 running, 5 pending".
func (s *State) Summary() string {
	n := map[Status]int{}
	for _, st := range s.Stages {
		n[st.Status]++
	}
	var keys []string
	for k := range n {
		keys = append(keys, string(k))
	}
	sort.Strings(keys)
	out := ""
	for _, k := range keys {
		if out != "" {
			out += ", "
		}
		out += fmt.Sprintf("%d %s", n[Status(k)], k)
	}
	return out
}

// InitFinish lists the finish steps (handoff first, commit excluded: it runs
// inside each stage), all pending.
func (s *State) InitFinish() {
	s.Final = []FinishStep{{Name: StepHandoff, Status: StepPending}}
	for _, f := range s.Plan.FinishSteps() {
		if f != FinishCommit {
			s.Final = append(s.Final, FinishStep{Name: f, Status: StepPending})
		}
	}
	s.Handoff = ""
}

// Step returns the finish step named name.
func (s *State) Step(name string) *FinishStep {
	for i := range s.Final {
		if s.Final[i].Name == name {
			return &s.Final[i]
		}
	}
	return nil
}

// SetFinish changes a finish step's status (and note, when given).
func (s *State) SetFinish(name, status, note string) error {
	switch status {
	case StepPending, StepSent, StepDone, StepFailed, StepSkipped:
	default:
		return fmt.Errorf("status %q (done, failed, skipped)", status)
	}
	st := s.Step(name)
	if st == nil {
		var names []string
		for _, f := range s.Final {
			names = append(names, f.Name)
		}
		if len(names) == 0 {
			return fmt.Errorf("plan %s has not reached its finish steps", s.ID)
		}
		return fmt.Errorf("no finish step %q in %s (%s)", name, s.ID, strings.Join(names, ", "))
	}
	st.Status, st.Updated = status, time.Now()
	if note != "" || status == StepPending || status == StepSent {
		st.Note = note
	}
	return nil
}

// Finished reports whether every stage is done and every finish step done or
// skipped.
func (s *State) Finished() bool {
	if !s.Complete() || len(s.Final) == 0 {
		return false
	}
	for _, f := range s.Final {
		if f.Status != StepDone && f.Status != StepSkipped {
			return false
		}
	}
	return true
}

// Copy returns a deep copy (stages and finish steps).
func (s *State) Copy() State {
	c := *s
	c.Stages = make(map[string]*StageState, len(s.Stages))
	for id, st := range s.Stages {
		cp := *st
		if st.Progress != nil {
			progress := *st.Progress
			cp.Progress = &progress
		}
		cp.Commits = append([]string(nil), st.Commits...)
		c.Stages[id] = &cp
	}
	c.Final = make([]FinishStep, len(s.Final))
	for i, f := range s.Final {
		c.Final[i] = f
		if f.Merged != nil {
			c.Final[i].Merged = make(map[string]bool, len(f.Merged))
			for k, v := range f.Merged {
				c.Final[i].Merged[k] = v
			}
		}
	}
	return c
}

// Save writes state.json atomically.
func (s *State) Save() error {
	if s.path == "" {
		return nil
	}
	b, err := json.MarshalIndent(s, "", "  ")
	if err != nil {
		return err
	}
	tmp := s.path + ".tmp"
	if err := os.WriteFile(tmp, b, 0o600); err != nil {
		return err
	}
	return os.Rename(tmp, s.path)
}

// LoadState reads a state.json.
func LoadState(path string) (*State, error) {
	b, err := os.ReadFile(path)
	if err != nil {
		return nil, err
	}
	var s State
	if err := json.Unmarshal(b, &s); err != nil {
		return nil, fmt.Errorf("%s: %w", path, err)
	}
	if s.Plan == nil || s.Stages == nil {
		return nil, fmt.Errorf("%s: incomplete state", path)
	}
	s.path = path
	return &s, nil
}

// Dir is the state directory of a plan.
func (s *State) Dir() string { return filepath.Dir(s.path) }

package daemon

import (
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"time"

	"github.com/tomasweigenast/better-code/internal/agent"
	"github.com/tomasweigenast/better-code/internal/delegation"
	"github.com/tomasweigenast/better-code/internal/events"
	"github.com/tomasweigenast/better-code/internal/ipc"
	"github.com/tomasweigenast/better-code/internal/plan"
	"github.com/tomasweigenast/better-code/internal/session"
	"github.com/tomasweigenast/better-code/internal/workflow"
)

// SessionEvent is published on the bus when a session starts or exits.
const SessionEvent = "bc.session"

// SessionNotice is the payload of SessionEvent.
type SessionNotice struct {
	Action string       `json:"action"` // start | exit
	Info   session.Info `json:"info"`
}

func (d *Daemon) publishSession(action string, s *session.Session) {
	b, _ := json.Marshal(SessionNotice{Action: action, Info: s.Info()})
	d.Publish(events.Event{Time: time.Now(), SessionID: s.ID, Name: SessionEvent, Payload: b})
}

// NewSession starts a session, optionally named; an empty cmd runs claude
// with bc's hooks.
func (d *Daemon) NewSession(dir, name string, cmd []string, rows, cols uint16) (string, error) {
	if name != "" {
		if err := d.checkName("", name); err != nil {
			return "", err
		}
	}
	o := startOpts{rows: rows, cols: cols, name: name}
	if len(cmd) == 0 {
		// Interactive claude: pin its session id so a restarted daemon can
		// resume exactly this conversation (not the dir's most recent one).
		o.save = &savedSession{ClaudeID: newUUID(), Name: name, Rows: rows, Cols: cols, Started: time.Now()}
		cmd = d.claudeCommand(plan.SessionOpts{ClaudeID: o.save.ClaudeID, Name: name})
	}
	s, err := d.startSession(dir, cmd, o)
	if err != nil {
		return "", err
	}
	return s.ID, nil
}

// Attach subscribes to a session's output (backlog first).
func (d *Daemon) Attach(id string) (backlog []byte, out <-chan []byte, cancel func(), err error) {
	s, err := d.get(id)
	if err != nil {
		return nil, nil, nil, err
	}
	backlog, out, cancel = s.Subscribe()
	return backlog, out, cancel, nil
}

// Resize changes a session's terminal size.
func (d *Daemon) Resize(id string, rows, cols uint16) error {
	s, err := d.get(id)
	if err != nil {
		return err
	}
	return s.Resize(rows, cols)
}

// DelegationList lists active and recent `bc delegate` runs.
func (d *Daemon) DelegationList() []delegation.Info { return d.Delegations.List() }

var errCheckStopped = errors.New("check stopped by user")

// StopDelegation stops one check without cancelling its workflow or siblings.
func (d *Daemon) StopDelegation(id string) error {
	if ch, ok := d.waiting.Load(id); ok {
		select {
		case ch.(chan *workflow.AgentSpec) <- nil:
		default:
		}
		return nil
	}
	cancel, ok := d.delegationCancels.Load(id)
	if !ok {
		return fmt.Errorf("check %q is no longer running or cannot be stopped", id)
	}
	cancel.(context.CancelCauseFunc)(errCheckStopped)
	return nil
}

// AttachDelegation subscribes to a delegation's output (backlog first); the
// channel closes when it ends.
func (d *Daemon) AttachDelegation(id string) ([]byte, <-chan []byte, func(), error) {
	backlog, out, cancel, ok := d.Delegations.Attach(id)
	if !ok {
		return nil, nil, nil, fmt.Errorf("no such delegation %q", id)
	}
	return backlog, out, cancel, nil
}

// PlanStates returns a copy of every plan's state.
func (d *Daemon) PlanStates() []plan.State { return d.Plans.Snapshot() }

// WorkflowStates returns the workflow state of every armed session.
func (d *Daemon) WorkflowStates() map[string]workflow.State { return d.Engine.States() }

func (d *Daemon) WorkflowApprovals() map[string]workflow.Approval { return d.Engine.Approvals() }

func (d *Daemon) WorkflowCheckDecisions() map[string]string { return d.Engine.CheckDecisions() }

// WorkflowAction runs a workflow action (start, approve, reject, queue-add...).
func (d *Daemon) WorkflowAction(id, action, text string) (string, error) {
	return result(d.workflowOp(ipc.Request{ID: id, Action: action, Text: text}))
}

// PlanAction runs a plan action (start, approve, reject, retry, cancel...).
func (d *Daemon) PlanAction(id, action, stage, text string) (string, error) {
	req := ipc.Request{ID: id, Action: action, Stage: stage, Text: text}
	if action == "handoff" {
		req.Name = text // the session that gets the finish steps
	}
	return result(d.planOp(req))
}

// PlanSwitchStage changes a stage's agent (dashboard).
func (d *Daemon) PlanSwitchStage(id, stage string, ed plan.StageEdit) (string, error) {
	b, err := json.Marshal(ed)
	if err != nil {
		return "", err
	}
	return result(d.planOp(ipc.Request{ID: id, Action: "switch", Stage: stage, Payload: b}))
}

// PlanEditStage changes a pending stage's options (dashboard).
func (d *Daemon) PlanEditStage(id, stage string, ed plan.StageEdit) (string, error) {
	b, err := json.Marshal(ed)
	if err != nil {
		return "", err
	}
	return result(d.planOp(ipc.Request{ID: id, Action: "edit", Stage: stage, Payload: b}))
}

// Backends lists the backends available for a plan's project (or project).
func (d *Daemon) Backends(planID, project string) ([]agent.BackendInfo, error) {
	if planID != "" {
		found := false
		for _, st := range d.Plans.Snapshot() {
			if st.ID == planID {
				project, found = st.Project, true
				break
			}
		}
		if !found {
			return nil, fmt.Errorf("no such plan %q", planID)
		}
	}
	reg, err := d.Registry(project)
	if err != nil {
		return nil, err
	}
	return reg.Infos(), nil
}

func result(r ipc.Response) (string, error) {
	if !r.OK {
		return "", errors.New(r.Error)
	}
	return r.Message, nil
}

// Package channel defines how remote front-ends (Telegram, later others)
// drive the daemon. The daemon implements Control; channels consume it.
package channel

import (
	"context"

	"github.com/tomasweigenast/better-code/internal/ask"
	"github.com/tomasweigenast/better-code/internal/events"
	"github.com/tomasweigenast/better-code/internal/plan"
	"github.com/tomasweigenast/better-code/internal/session"
	"github.com/tomasweigenast/better-code/internal/workflow"
)

// Control is the daemon surface available to channels.
type Control interface {
	Sessions() []session.Info
	// Send pastes text into a session, optionally pressing Enter.
	Send(id, text string, enter bool) error
	// Raw writes raw bytes (e.g. Esc) into a session's PTY.
	Raw(id string, b []byte) error
	Kill(id string) error
	Subscribe() (<-chan events.Event, func())
}

// Workflow is the optional workflow surface; the daemon implements it and
// channels discover it with a type assertion.
type Workflow interface {
	WorkflowStart(id string) (string, error)
	WorkflowStatus(id string) string
	Approve(id string) error
	Reject(id, feedback string) error
	QueueAdd(id, text string) (string, error)
	QueueList(id string) ([]string, error)
	// WorkflowStates is every armed workflow by session id.
	WorkflowStates() map[string]workflow.State
}

// Plans is the optional multi-stage plan surface. Stage approvals go through
// Workflow.Approve/Reject with the stage's session id.
type Plans interface {
	PlanList() string
	PlanStatus(id string) (string, error)
	PlanAnswer(id, stage, text string) error
	// PlanAction runs start, cancel, clean, retry, approve, reject... on a
	// plan (stage-scoped actions take stage).
	PlanAction(id, action, stage, text string) (string, error)
	PlanStates() []plan.State
}

// Agents is the optional surface to control the agents bc runs headless
// (checks, headless stages): stop one or hand its work to another agent.
type Agents interface {
	StopDelegation(id string) error
	SwitchDelegation(id string, to workflow.AgentSpec) error
}

// Renamer is the optional surface to name sessions.
type Renamer interface {
	Rename(id, name string) error
}

// Questions is the optional surface for agent questions (`bc ask`).
type Questions interface {
	AnswerQuestion(id, text string) error
	QuestionList() []ask.Question
}

// Channel is a remote front-end. Run blocks until ctx is cancelled.
type Channel interface {
	Name() string
	Run(ctx context.Context, ctl Control) error
}

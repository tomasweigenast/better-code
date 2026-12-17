package workflow

import (
	"crypto/rand"
	"fmt"
	"regexp"
	"strings"

	"github.com/tomasweigenast/better-code/internal/prompts"
)

// State is where a session is in the loop.
type State string

const (
	Idle                State = "idle"                 // armed, no prompt in flight
	WaitingConfirmation State = "waiting_confirmation" // stopped before reporting completion
	Running             State = "running"              // Claude is working on a prompt
	Continuing          State = "continuing"           // follow-up to a result awaiting approval
	AwaitingChecks      State = "awaiting_checks"      // waiting for the user to opt into checks
	Checking            State = "checking"             // a delegated review/tests agent is running
	Fixing              State = "fixing"               // Claude is fixing findings
	AwaitingApproval    State = "awaiting_approval"    // waiting for the user's OK
	Committing          State = "committing"           // Claude is committing
	Clearing            State = "clearing"             // /clear sent, waiting for the new session
)

const (
	blockingFindings = "Blocking check findings remain after the configured fix rounds."
	checksSkipped    = "Checks were skipped for this turn."
)

// ActionKind is what the engine must do after a transition.
type ActionKind int

const (
	Inject   ActionKind = iota // paste Text into the session and press Enter
	Delegate                   // run Role with Text as brief; report with Result
	Notify                     // tell the user Text; Ask means it needs a decision
	ClearCtx                   // send /clear
	Next                       // pop the queue and call NextPrompt
	Done                       // the after-approval steps finished
)

type Action struct {
	Kind ActionKind
	Role string // Delegate: the step name (the role for presets)
	Step Step   // Delegate: the step to run
	Text string
	Ask  bool
}

// Machine tracks the workflow for one session. Inputs return the actions
// the engine has to execute.
type Machine struct {
	Cfg   Config
	State State

	stage         int     // index into the step groups
	groups        []Group // Cfg.Groups(), fixed when the checks start
	results       map[string]stepResult
	rounds        int      // fix rounds used for the current prompt
	step          int      // index into Cfg.AfterApproval
	risk          bool     // an unresolved RISK blocks auto-approval
	notes         []string // per-stage summaries for the approval message
	lastMsg       string   // last assistant message, used to brief delegates
	prompt        string
	fix           string
	decision      string
	followUp      string
	checkDecision string
	answerAllowed bool
}

// Progress is the part of a stage's workflow needed across process exits.
type Progress struct {
	State         State  `json:"state,omitempty"`
	Summary       string `json:"summary,omitempty"`
	Fix           string `json:"fix,omitempty"`
	Decision      string `json:"decision,omitempty"`
	Rounds        int    `json:"rounds,omitempty"`
	FollowUp      string `json:"follow_up,omitempty"`
	CheckDecision string `json:"check_decision,omitempty"`
}

func (m *Machine) Progress() Progress {
	return Progress{
		State: m.State, Summary: m.lastMsg, Fix: m.fix, Decision: m.decision,
		Rounds: m.rounds, FollowUp: m.followUp, CheckDecision: m.checkDecision,
	}
}

// PendingFollowUp reports whether recovery should restore a user decision.
func (p Progress) PendingFollowUp() bool {
	return p.State == AwaitingChecks || (p.State == AwaitingApproval && p.Decision == checksSkipped)
}

func (m *Machine) ResumePendingFollowUp(prompt string, progress Progress) []Action {
	m.Begin(prompt)
	m.State, m.lastMsg, m.decision = progress.State, progress.Summary, progress.Decision
	m.followUp, m.checkDecision = progress.FollowUp, progress.CheckDecision
	m.answerAllowed = false
	return m.followUpNotice()
}

// CheckPosition identifies the current check group and fix round.
func (m *Machine) CheckPosition() (group, round int) { return m.stage, m.rounds }

// ResumeChecks restarts the checks with the last confirmed answer.
func (m *Machine) ResumeChecks(prompt string, progress Progress) []Action {
	m.Begin(prompt)
	m.rounds, m.followUp = progress.Rounds, progress.FollowUp
	return m.Stop(progress.Summary)
}

// ResumeCommit continues the commit that was already approved.
func (m *Machine) ResumeCommit(prompt string, progress Progress) []Action {
	m.Begin(prompt)
	m.lastMsg, m.rounds = progress.Summary, progress.Rounds
	return m.approve()
}

// ResumeWork starts a fresh turn and carries over the pending correction.
func (m *Machine) ResumeWork(prompt, continuation string, progress Progress) []Action {
	actions := m.Begin(prompt)
	m.lastMsg, m.fix, m.rounds = progress.Summary, progress.Fix, progress.Rounds
	m.followUp = progress.FollowUp
	if m.fix != "" {
		m.State = Fixing
	}
	if progress.State == Continuing {
		m.State = Continuing
	}
	actions[0].Text = continuation
	return actions
}

const ReadyMarker = "BC_READY"

// Confirmed removes the completion marker only when it is the final line.
func Confirmed(message string) (string, bool) {
	text := strings.TrimRight(message, " \t\r\n")
	before, last := "", text
	if at := strings.LastIndexByte(text, '\n'); at >= 0 {
		before, last = text[:at], text[at+1:]
	}
	if last != ReadyMarker {
		return message, false
	}
	return strings.TrimRight(before, " \t\r\n"), true
}

func WithReadyInstruction(prompt string) string {
	return prompt + "\n\n" + prompts.Render("workflow.ready", nil)
}

// AgentStop handles a normal agent turn, which may have ended mid-task.
func (m *Machine) AgentStop(message string) []Action {
	switch m.State {
	case Continuing:
		if !m.answerAllowed {
			return nil
		}
		m.answerAllowed = false
		m.lastMsg, _ = Confirmed(message)
		m.State, m.checkDecision = AwaitingChecks, rand.Text()
		return m.followUpNotice()
	case Running, Fixing, WaitingConfirmation:
		if !m.answerAllowed {
			return nil
		}
		m.answerAllowed = false
		if answer, ok := Confirmed(message); ok {
			return m.Stop(answer)
		}
		m.State = WaitingConfirmation
		return []Action{{Kind: Notify, Text: "Waiting for agent confirmation"}}
	case Committing:
		if !m.answerAllowed {
			return nil
		}
		m.answerAllowed = false
		return m.Stop(message)
	}
	return nil
}

type stepResult struct {
	text string
	err  error
}

func NewMachine(cfg Config) *Machine { return &Machine{Cfg: cfg, State: Idle} }

var findingRe = regexp.MustCompile(`(?m)^[\s>*\-•]*\**(RISK|NIT|INFO)\**\b`)

// ParseFindings counts tagged findings in an agent answer.
func ParseFindings(text string) (risk, nit, info int) {
	for _, m := range findingRe.FindAllStringSubmatch(text, -1) {
		switch m[1] {
		case "RISK":
			risk++
		case "NIT":
			nit++
		case "INFO":
			info++
		}
	}
	return
}

// Finding is one tagged line of an agent answer.
type Finding struct {
	Kind string // RISK, NIT or INFO
	Text string // the rest of the line
}

var findingLineRe = regexp.MustCompile(`(?m)^[\s>*\-•]*\**(RISK|NIT|INFO)\**\b\**[\s:.\-–—]*(.*)$`)

// Findings extracts the tagged findings of an agent answer (the lines
// ParseFindings counts).
func Findings(text string) []Finding {
	var out []Finding
	for _, m := range findingLineRe.FindAllStringSubmatch(text, -1) {
		out = append(out, Finding{Kind: m[1], Text: strings.TrimSpace(strings.Trim(strings.TrimSpace(m[2]), "*"))})
	}
	return out
}

// TestResult is the last explicit verdict line of an answer: "OK", "FALLA"
// or "" when there is none.
func TestResult(text string) string {
	ms := resultRe.FindAllStringSubmatch(text, -1)
	if len(ms) == 0 {
		return ""
	}
	return strings.ToUpper(ms[len(ms)-1][1])
}

var resultRe = regexp.MustCompile(`(?mi)^[\s*]*RESULTADO:?\**\s*(OK|FALLA)`)

// Verdict classifies a step's answer: "fail" (the run failed), "fix" (RISK
// findings or failing tests, sent back to the stage) or "ok".
func Verdict(text string, err error) string {
	if err != nil {
		return "fail"
	}
	if risk, _, _ := ParseFindings(text); risk > 0 || testsFailed(text) {
		return "fix"
	}
	return "ok"
}

// HasTestResult reports whether the answer includes an explicit test verdict.
func HasTestResult(text string) bool { return resultRe.MatchString(text) }

// testsFailed reports whether a tests answer declares failure.
func testsFailed(text string) bool {
	ms := resultRe.FindAllStringSubmatch(text, -1)
	return len(ms) > 0 && strings.EqualFold(ms[len(ms)-1][1], "FALLA")
}

// Begin starts a prompt: Idle (or finished) -> Running.
func (m *Machine) Begin(prompt string) []Action {
	m.State, m.prompt = Running, prompt
	m.lastMsg, m.fix, m.decision, m.answerAllowed = "", "", "", true
	m.followUp, m.checkDecision = "", ""
	m.stage, m.rounds, m.step, m.risk, m.notes = 0, 0, 0, false, nil
	return []Action{{Kind: Inject, Text: prompt}}
}

// Observe notes a prompt the user typed themselves while armed.
func (m *Machine) Observe(prompt string) []Action {
	switch m.State {
	case AwaitingApproval:
		if m.decision == blockingFindings || m.decision == checksSkipped {
			m.beginFollowUp(prompt)
			return []Action{{Kind: Notify, Text: "Approval withdrawn after a follow-up message."}}
		}
	case Continuing, AwaitingChecks:
		wasWaiting := m.State == AwaitingChecks
		m.beginFollowUp(prompt)
		if wasWaiting {
			return []Action{{Kind: Notify, Text: "Checks decision withdrawn after a follow-up message."}}
		}
	case Idle:
		m.Begin(prompt)
	case WaitingConfirmation:
		m.State = Running
		if m.fix != "" {
			m.State = Fixing
		}
		m.answerAllowed = true
	case Running, Fixing, Committing:
		m.answerAllowed = true
	}
	return nil
}

func (m *Machine) beginFollowUp(prompt string) {
	m.State, m.answerAllowed = Continuing, true
	m.followUp, m.checkDecision = prompt, ""
	m.lastMsg, m.fix, m.decision, m.rounds = "", "", "", 0
}

func (m *Machine) DecideChecks(id string, run bool) ([]Action, error) {
	if m.State != AwaitingChecks || id == "" || id != m.checkDecision {
		return nil, fmt.Errorf("this turn no longer has a pending checks decision")
	}
	m.checkDecision = ""
	if run {
		m.State = Running
		return m.Stop(m.lastMsg), nil
	}
	m.State, m.decision = AwaitingApproval, checksSkipped
	return m.followUpNotice(), nil
}

func (m *Machine) followUpNotice() []Action {
	if m.State == AwaitingChecks {
		return []Action{{Kind: Notify, Text: "Run checks for this turn?"}}
	}
	return []Action{{Kind: Notify, Ask: true, Text: checksSkipped + " Approve the new result?"}}
}

// NextPrompt answers a Next action.
func (m *Machine) NextPrompt(prompt string, ok bool) []Action {
	if !ok {
		m.State = Idle
		return []Action{{Kind: Notify, Text: "✅ cola vacía, sesión en espera"}}
	}
	return m.Begin(prompt)
}

// Stop is Claude finishing a turn.
func (m *Machine) Stop(lastMsg string) []Action {
	switch m.State {
	case Running, Fixing, WaitingConfirmation:
		m.lastMsg, m.fix, m.decision = lastMsg, "", ""
		m.stage = 0
		m.notes = nil
		m.risk = false
		return m.runStage()
	case Committing:
		m.step++
		return m.runAfter()
	}
	return nil
}

func (m *Machine) brief(st Step) string {
	prompt := m.prompt
	if m.followUp != "" {
		prompt += "\n\nFollow-up message:\n" + m.followUp
	}
	vars := map[string]any{"Prompt": prompt, "LastMessage": m.lastMsg, "TestsBy": m.Cfg.TestsBy}
	switch st.Role {
	case StepReview:
		return prompts.Render("workflow.review_brief", vars)
	case StepTests:
		return prompts.Render("workflow.tests_brief", vars)
	}
	vars["Name"], vars["Instructions"] = st.Name, st.Prompt
	return prompts.Render("workflow.custom_brief", vars)
}

// runStage starts every step of the current group (in parallel).
func (m *Machine) runStage() []Action {
	if m.stage == 0 {
		m.groups = m.Cfg.Groups()
	}
	if m.stage >= len(m.groups) {
		return m.pipelineDone()
	}
	m.State = Checking
	g := m.groups[m.stage]
	m.results = map[string]stepResult{}
	names := make([]string, len(g))
	for i, st := range g {
		names[i] = st.Name
	}
	acts := []Action{{Kind: Notify, Text: fmt.Sprintf("🔎 %s en curso (%d/%d)", strings.Join(names, " + "), m.stage+1, len(m.groups))}}
	for _, st := range g {
		acts = append(acts, Action{Kind: Delegate, Role: st.Name, Step: st, Text: m.brief(st)})
	}
	return acts
}

// Result is the answer (or failure) of a step of the current group. The group
// is judged once all its steps answered.
func (m *Machine) Result(name, text string, err error) []Action {
	if m.State != Checking || m.stage >= len(m.groups) {
		return nil
	}
	g := m.groups[m.stage]
	known := false
	for _, st := range g {
		known = known || st.Name == name
	}
	if _, dup := m.results[name]; !known || dup {
		return nil
	}
	m.results[name] = stepResult{text, err}
	if len(m.results) < len(g) {
		return nil
	}
	var failedSteps []string
	var findings []string
	fix := false
	for _, st := range g {
		r := m.results[st.Name]
		if r.err != nil {
			failedSteps = append(failedSteps, fmt.Sprintf("%s: %v", st.Name, r.err))
			continue
		}
		risk, nit, info := ParseFindings(r.text)
		failed := testsFailed(r.text)
		m.notes = append(m.notes, fmt.Sprintf("• %s: %d RISK, %d NIT, %d INFO%s", st.Name, risk, nit, info, map[bool]string{true: ", FALLA"}[failed]))
		switch {
		case risk > 0 || failed:
			fix = true
			findings = append(findings, fmt.Sprintf("## %s\n\n%s", st.Name, r.text))
		case risk+nit+info > 0:
			m.notes = append(m.notes, r.text)
		}
	}
	if len(failedSteps) > 0 {
		m.State = AwaitingApproval
		m.decision = fmt.Sprintf("Check failed: %s", strings.Join(failedSteps, "; "))
		return []Action{{Kind: Notify, Ask: true,
			Text: fmt.Sprintf("⚠️ falló: %s\n\nNo se puede auto-aprobar. ¿Aprobar igual o rechazar?", strings.Join(failedSteps, "; "))}}
	}
	if fix {
		names := make([]string, len(g))
		for i, st := range g {
			names[i] = st.Name
		}
		who := strings.Join(names, " + ")
		text := strings.Join(findings, "\n\n")
		if m.rounds < m.Cfg.Limits.MaxReviewRounds {
			m.rounds++
			m.State = Fixing
			m.fix = prompts.Render("workflow.fix", map[string]any{"Role": who, "Findings": text})
			return []Action{
				{Kind: Notify, Text: fmt.Sprintf("🔧 %s encontró problemas, ronda de fix %d/%d", who, m.rounds, m.Cfg.Limits.MaxReviewRounds)},
				{Kind: Inject, Text: m.fix},
			}
		}
		m.risk = true
		m.notes = append(m.notes, fmt.Sprintf("• %s: quedan problemas sin resolver tras %d rondas:\n%s", who, m.rounds, text))
	}
	m.stage++
	return m.runStage()
}

func (m *Machine) pipelineDone() []Action {
	summary := strings.Join(m.notes, "\n")
	if summary == "" {
		summary = "(sin etapas de pipeline)"
	}
	if m.Cfg.OnDone == OnDoneAuto && !m.risk {
		acts := []Action{{Kind: Notify, Text: "✅ auto-aprobado\n\n" + summary}}
		return append(acts, m.approve()...)
	}
	m.State = AwaitingApproval
	why := ""
	if m.risk {
		m.decision = blockingFindings
		why = "\n\n⚠️ hay RISK sin resolver: no se auto-aprueba."
	}
	return []Action{{Kind: Notify, Ask: true, Text: "⏸ listo para tu OK\n\n" + summary + why}}
}

func (m *Machine) approve() []Action {
	m.step = 0
	m.decision = ""
	return m.runAfter()
}

// Approve is the user's OK.
func (m *Machine) Approve() []Action {
	if m.State != AwaitingApproval {
		return nil
	}
	return m.approve()
}

// Reject sends the user's feedback back to Claude for another fix.
func (m *Machine) Reject(feedback string) []Action {
	if m.State != AwaitingApproval {
		return nil
	}
	m.State = Fixing
	m.rounds = 0
	if strings.TrimSpace(feedback) == "" {
		feedback = prompts.Render("workflow.reject_empty", nil)
	} else {
		feedback = prompts.Render("workflow.reject", map[string]any{"Feedback": feedback})
	}
	m.fix, m.decision = feedback, ""
	return []Action{{Kind: Inject, Text: feedback}}
}

func (m *Machine) runAfter() []Action {
	for m.step < len(m.Cfg.AfterApproval) {
		switch m.Cfg.AfterApproval[m.step] {
		case "commit":
			m.State = Committing
			return []Action{{Kind: Notify, Text: "📝 commiteando"}, {Kind: Inject, Text: m.Cfg.Commit()}}
		case "clear":
			m.State = Clearing
			return []Action{{Kind: ClearCtx}}
		case "next":
			m.State = Idle
			return []Action{{Kind: Next}}
		}
		m.step++
	}
	m.State = Idle
	return []Action{{Kind: Notify, Text: "✅ listo"}, {Kind: Done}}
}

// Cleared is the new context after /clear.
func (m *Machine) Cleared() []Action {
	if m.State != Clearing {
		return nil
	}
	m.step++
	return m.runAfter()
}

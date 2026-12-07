package workflow

import (
	"fmt"
	"regexp"
	"strings"
)

// State is where a session is in the loop.
type State string

const (
	Idle             State = "idle"              // armed, no prompt in flight
	Running          State = "running"           // Claude is working on a prompt
	Checking         State = "checking"          // a delegated review/tests agent is running
	Fixing           State = "fixing"            // Claude is fixing findings
	AwaitingApproval State = "awaiting_approval" // waiting for the user's OK
	Committing       State = "committing"        // Claude is committing
	Clearing         State = "clearing"          // /clear sent, waiting for the new session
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
	Role string
	Text string
	Ask  bool
}

// Machine is the pure state machine for one session. It performs no I/O: each
// input returns the actions the engine has to execute.
type Machine struct {
	Cfg   Config
	State State

	stage   int      // index into Cfg.Pipeline
	rounds  int      // fix rounds used for the current prompt
	step    int      // index into Cfg.AfterApproval
	risk    bool     // an unresolved RISK blocks auto-approval
	notes   []string // per-stage summaries for the approval message
	lastMsg string   // last assistant message, used to brief delegates
	prompt  string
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

var resultRe = regexp.MustCompile(`(?mi)^[\s*]*RESULTADO:?\**\s*(OK|FALLA)`)

// testsFailed reports whether a tests answer declares failure.
func testsFailed(text string) bool {
	ms := resultRe.FindAllStringSubmatch(text, -1)
	return len(ms) > 0 && strings.EqualFold(ms[len(ms)-1][1], "FALLA")
}

// Begin starts a prompt: Idle (or finished) -> Running.
func (m *Machine) Begin(prompt string) []Action {
	m.State, m.prompt = Running, prompt
	m.stage, m.rounds, m.step, m.risk, m.notes = 0, 0, 0, false, nil
	return []Action{{Kind: Inject, Text: prompt}}
}

// Observe notes a prompt the user typed themselves while armed.
func (m *Machine) Observe() {
	if m.State == Idle {
		m.State = Running
		m.stage, m.rounds, m.step, m.risk, m.notes = 0, 0, 0, false, nil
	}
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
	case Running, Fixing:
		m.lastMsg = lastMsg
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

func (m *Machine) brief(role string) string {
	var sb strings.Builder
	switch role {
	case "review":
		sb.WriteString("Revisá los cambios sin commitear del repositorio.")
	default:
		sb.WriteString("Escribí y ejecutá los tests de los cambios sin commitear del repositorio. " +
			"Terminá con una línea `RESULTADO: OK` o `RESULTADO: FALLA`.")
	}
	if m.prompt != "" {
		sb.WriteString("\n\nPrompt original:\n" + m.prompt)
	}
	if m.lastMsg != "" {
		sb.WriteString("\n\nResumen del agente al terminar:\n" + m.lastMsg)
	}
	return sb.String()
}

func (m *Machine) runStage() []Action {
	if m.stage >= len(m.Cfg.Pipeline) {
		return m.pipelineDone()
	}
	m.State = Checking
	role := m.Cfg.Pipeline[m.stage]
	return []Action{
		{Kind: Notify, Text: fmt.Sprintf("🔎 %s en curso (%d/%d)", role, m.stage+1, len(m.Cfg.Pipeline))},
		{Kind: Delegate, Role: role, Text: m.brief(role)},
	}
}

// Result is the answer (or failure) of the delegate started for the current stage.
func (m *Machine) Result(role, text string, err error) []Action {
	if m.State != Checking || m.stage >= len(m.Cfg.Pipeline) || m.Cfg.Pipeline[m.stage] != role {
		return nil
	}
	if err != nil {
		m.State = AwaitingApproval
		return []Action{{Kind: Notify, Ask: true,
			Text: fmt.Sprintf("⚠️ %s falló: %v\n\nNo se puede auto-aprobar. ¿Aprobar igual o rechazar?", role, err)}}
	}
	risk, nit, info := ParseFindings(text)
	failed := role == "tests" && testsFailed(text)
	m.notes = append(m.notes, fmt.Sprintf("• %s: %d RISK, %d NIT, %d INFO%s", role, risk, nit, info, map[bool]string{true: ", tests FALLAN"}[failed]))
	if risk > 0 || failed {
		if m.rounds < m.Cfg.Limits.MaxReviewRounds {
			m.rounds++
			m.State = Fixing
			return []Action{
				{Kind: Notify, Text: fmt.Sprintf("🔧 %s encontró problemas, ronda de fix %d/%d", role, m.rounds, m.Cfg.Limits.MaxReviewRounds)},
				{Kind: Inject, Text: fmt.Sprintf("El %s independiente encontró problemas bloqueantes. Corregí los RISK (y tests que fallen) y avisame cuando termines:\n\n%s", role, text)},
			}
		}
		m.risk = true
		m.notes = append(m.notes, fmt.Sprintf("• %s: quedan problemas sin resolver tras %d rondas:\n%s", role, m.rounds, text))
	} else if risk+nit+info > 0 {
		m.notes = append(m.notes, text)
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
		why = "\n\n⚠️ hay RISK sin resolver: no se auto-aprueba."
	}
	return []Action{{Kind: Notify, Ask: true, Text: "⏸ listo para tu OK\n\n" + summary + why}}
}

func (m *Machine) approve() []Action {
	m.step = 0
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
		feedback = "No aprobé el resultado. Preguntame qué hay que corregir."
	} else {
		feedback = "No aprobé el resultado. Corregí lo siguiente y avisame:\n\n" + feedback
	}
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

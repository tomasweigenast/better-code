package daemon

import (
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"slices"
	"strings"
	"text/tabwriter"
	"time"

	"github.com/tomasweigenast/better-code/internal/agent"
	"github.com/tomasweigenast/better-code/internal/channel"
	"github.com/tomasweigenast/better-code/internal/delegation"
	"github.com/tomasweigenast/better-code/internal/events"
	"github.com/tomasweigenast/better-code/internal/globalcfg"
	"github.com/tomasweigenast/better-code/internal/ipc"
	"github.com/tomasweigenast/better-code/internal/live"
	"github.com/tomasweigenast/better-code/internal/tlog"
	"github.com/tomasweigenast/better-code/internal/workflow"
)

// StalledAlert is the live.Alert kind of a run waiting for the user to pick
// the agent that takes over.
const StalledAlert = "agent_stalled"

// switchCause cancels a running agent so another one takes over its work.
type switchCause struct{ to workflow.AgentSpec }

func (*switchCause) Error() string { return "agent switched by the user" }

// stallSettings are the global stall policy and idle timeout.
func stallSettings() (policy string, idle time.Duration) {
	cfg, err := globalcfg.Load()
	if err != nil {
		cfg = globalcfg.Default()
	}
	return cfg.StallPolicy(), cfg.AgentIdle()
}

func agentLabel(backend, model string) string {
	if model != "" {
		return backend + "/" + model
	}
	return backend
}

// supervise runs a workflow/plan agent until it answers: when it stalls
// (policy ask) it waits for the user to pick another agent, and when the
// user switches it (SwitchDelegation) the new agent takes over its work.
func (d *Daemon) supervise(ctx context.Context, reg *agent.Registry, be agent.Backend, req agent.Request, del workflow.Delegation, info *delegation.Info) (string, error) {
	brief := req.Brief
	rec := &agent.Recorder{}
	req.Recorder = rec
	for {
		actx, cancel := context.WithCancelCause(ctx)
		d.delegationCancels.Store(info.ID, cancel)
		out, err := be.Run(actx, req)
		d.delegationCancels.Delete(info.ID)
		cause := context.Cause(actx)
		cancel(nil)
		if ctx.Err() != nil {
			return out, err
		}
		var to *workflow.AgentSpec
		reason := ""
		var sc *switchCause
		switch {
		case errors.Is(cause, errCheckStopped):
			tlog.Emit(req.Out, tlog.Entry{Kind: tlog.KindBC, Text: errCheckStopped.Error(), Error: true})
			return out, errCheckStopped
		case errors.As(cause, &sc):
			to, reason = &sc.to, "cambio pedido por el usuario"
		default:
			u, ok := agent.AsUnavailable(err)
			if !ok || req.OnStall != agent.StallAsk {
				return out, err
			}
			reason = u.Error()
			to = d.waitForAgent(ctx, del, info, reason, req.Out)
			if to == nil {
				if ctx.Err() == nil {
					err = fmt.Errorf("%w (%v)", errCheckStopped, err)
				}
				return out, err
			}
		}
		next, gerr := reg.Get(to.Backend)
		for gerr != nil {
			// A wrong pick must not lose the run: ask again.
			to = d.waitForAgent(ctx, del, info, reason+"; "+gerr.Error(), req.Out)
			if to == nil {
				if ctx.Err() == nil {
					err = fmt.Errorf("%w (%v)", errCheckStopped, err)
				}
				return out, err
			}
			next, gerr = reg.Get(to.Backend)
		}
		from := agentLabel(be.Name(), req.Model)
		be = next
		req.Backend, req.Model, req.Effort = be.Name(), to.Model, to.Effort
		if to.ACPPolicy != "" {
			req.ACPPolicy = to.ACPPolicy
		}
		req.Brief = agent.HandoffBrief(agent.Handoff{Brief: brief, From: from, Reason: reason, Dir: del.Dir}, rec)
		rec.Reset()
		change := fmt.Sprintf("%s → %s: %s", from, agentLabel(be.Name(), req.Model), reason)
		info.Backend, info.Model, info.Effort = be.Name(), req.Model, req.Effort
		info.Switches = append(info.Switches, change)
		info.Waiting = ""
		d.delegationEvent(delegation.EventName, delegation.Notice{Action: "update", Info: *info})
		tlog.Emit(req.Out, tlog.Entry{Kind: tlog.KindBC, Text: "cambio de agente: " + change})
		tlog.Emit(req.Out, tlog.Entry{Kind: tlog.KindSent, Role: del.Role, Text: req.Brief})
	}
}

// waitForAgent parks a stalled run until the user picks the agent that
// takes over (nil: stopped, or ctx ended).
func (d *Daemon) waitForAgent(ctx context.Context, del workflow.Delegation, info *delegation.Info, reason string, out io.Writer) *workflow.AgentSpec {
	ch := make(chan *workflow.AgentSpec, 1)
	d.waiting.Store(info.ID, ch)
	defer d.waiting.Delete(info.ID)
	info.Waiting = reason
	d.delegationEvent(delegation.EventName, delegation.Notice{Action: "update", Info: *info})
	text := fmt.Sprintf("⚠️ %s (%s) se detuvo: %s. Elegí otro agente: bc agents switch %s --backend <b> [--model m] (o bc agents stop %s)",
		info.Role, agentLabel(info.Backend, info.Model), reason, info.ID, info.ID)
	tlog.Emit(out, tlog.Entry{Kind: tlog.KindBC, Text: text, Error: true})
	b, _ := json.Marshal(live.Alert{Session: del.Session, Kind: StalledAlert, Text: text, Delegation: info.ID})
	d.Publish(events.Event{Time: time.Now(), SessionID: del.Session, Name: live.AlertEvent, Payload: b})
	select {
	case to := <-ch:
		info.Waiting = ""
		if to == nil {
			d.delegationEvent(delegation.EventName, delegation.Notice{Action: "update", Info: *info})
		}
		return to
	case <-ctx.Done():
		return nil
	}
}

// SwitchDelegation hands a running (or stalled) workflow agent's work to
// another agent.
func (d *Daemon) SwitchDelegation(id string, to workflow.AgentSpec) error {
	if to.Backend == "" {
		to.Backend = "claude"
	}
	if ch, ok := d.waiting.Load(id); ok {
		select {
		case ch.(chan *workflow.AgentSpec) <- &to:
		default:
		}
		return nil
	}
	cancel, ok := d.delegationCancels.Load(id)
	if !ok {
		return fmt.Errorf("agent %q is no longer running or cannot be switched", id)
	}
	cancel.(context.CancelCauseFunc)(&switchCause{to: to})
	return nil
}

// SwitchAgent hands the running (or stalled) agent of parent whose role is
// one of roles to another agent (plan.AgentSwitcher).
func (d *Daemon) SwitchAgent(parent string, roles []string, to workflow.AgentSpec) bool {
	for _, r := range d.Delegations.List() {
		if r.Running && r.Parent == parent && slices.Contains(roles, r.Role) {
			return d.SwitchDelegation(r.ID, to) == nil
		}
	}
	return false
}

// stageStalled reacts to a plan stage's session that looks stuck or hit an
// API error: it tells the user how to switch the stage's agent, or (policy
// fail, usage limits only) cancels the stage.
func (d *Daemon) stageStalled(session, reason string, usageLimit bool) {
	planID, stage, _, ok := d.Plans.StageAt("", session)
	if !ok {
		return
	}
	// The hook and OpenTelemetry may both report the same failure.
	if last, ok := d.stallNoticed.Load(session); ok && time.Since(last.(time.Time)) < 5*time.Minute {
		return
	}
	d.stallNoticed.Store(session, time.Now())
	if policy, _ := stallSettings(); policy == agent.StallFail && usageLimit {
		d.Plans.Notify(planID, stage, "⚠️ el agente de la etapa se quedó sin uso ("+reason+"): se cancela (on_agent_stall: fail)")
		_ = d.Plans.CancelStage(planID, stage)
		return
	}
	d.Plans.Notify(planID, stage, fmt.Sprintf("⚠️ el agente de la etapa parece bloqueado (%s). Cambialo con: bc plan switch %s %s --model <m> "+
		"(o --executor headless --backend <b>), o cancelala: bc plan cancel %s %s", reason, planID, stage, planID, stage))
}

// agentsOp serves ipc.OpAgents.
func (d *Daemon) agentsOp(req ipc.Request) ipc.Response {
	switch req.Action {
	case "ls":
		var b strings.Builder
		w := tabwriter.NewWriter(&b, 0, 4, 2, ' ', 0)
		fmt.Fprintln(w, "ID\tROLE\tAGENT\tPARENT\tSTATE")
		for _, r := range d.Delegations.List() {
			if !r.Running {
				continue
			}
			state := "running"
			if r.Waiting != "" {
				state = "waiting: " + r.Waiting
			}
			fmt.Fprintf(w, "%s\t%s\t%s\t%s\t%s\n", r.ID, r.Role, agentLabel(r.Backend, r.Model), r.Parent, state)
		}
		w.Flush()
		return ipc.Response{OK: true, Message: strings.TrimRight(b.String(), "\n")}
	case "stop":
		if err := d.StopDelegation(req.ID); err != nil {
			return ipc.Response{Error: err.Error()}
		}
		return ipc.Response{OK: true, Message: "detenido"}
	case "switch":
		var to workflow.AgentSpec
		if err := json.Unmarshal(req.Payload, &to); err != nil {
			return ipc.Response{Error: err.Error()}
		}
		if err := d.SwitchDelegation(req.ID, to); err != nil {
			return ipc.Response{Error: err.Error()}
		}
		return ipc.Response{OK: true, Message: "cambio de agente pedido: " + agentLabel(firstNonEmptyStr(to.Backend, "claude"), to.Model)}
	}
	return ipc.Response{Error: fmt.Sprintf("unknown agents action %q", req.Action)}
}

func firstNonEmptyStr(a, b string) string {
	if a != "" {
		return a
	}
	return b
}

var _ channel.Agents = (*Daemon)(nil)

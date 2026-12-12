package daemon

import (
	"encoding/json"
	"fmt"
	"strings"

	"github.com/tomasweigenast/better-code/internal/ipc"
	"github.com/tomasweigenast/better-code/internal/plan"
)

// checkBackends verifies that every backend a plan uses is configured.
func (d *Daemon) checkBackends(project string, p *plan.Plan) error {
	reg, err := d.Registry(project)
	if err != nil {
		return err
	}
	for _, s := range p.Stages {
		r := p.Resolve(s)
		if r.Executor == plan.ExecHeadless || r.Kind == plan.KindCheckpoint {
			if _, err := reg.Get(r.Backend); err != nil {
				return fmt.Errorf("stage %s: %w", s.ID, err)
			}
		}
	}
	for role, a := range p.CheckAgents {
		if _, err := reg.Get(a.Backend); err != nil {
			return fmt.Errorf("check_agents.%s: %w", role, err)
		}
	}
	if a := p.ConflictAgent; a.Backend != "" {
		if _, err := reg.Get(a.Backend); err != nil {
			return fmt.Errorf("conflict_agent: %w", err)
		}
	}
	return nil
}

func (d *Daemon) planOp(req ipc.Request) ipc.Response {
	var msg string
	var err error
	e := d.Plans
	switch req.Action {
	case "submit":
		var p plan.Plan
		if err = json.Unmarshal(req.Payload, &p); err != nil {
			break
		}
		if err = d.checkBackends(req.Dir, &p); err != nil {
			break
		}
		var s *plan.State
		if s, err = e.Submit(req.Dir, &p, req.ID, req.Enter); err == nil {
			msg = s.ID
		}
	case "start":
		if err = e.Start(req.ID); err == nil {
			msg, err = e.Status(req.ID)
		}
	case "ls":
		msg = e.List()
	case "status":
		msg, err = e.Status(req.ID)
	case "approve":
		err = e.Approve(req.ID, req.Stage)
		msg = "aprobado"
	case "reject":
		err = e.Reject(req.ID, req.Stage, req.Text)
		msg = "rechazado"
	case "answer":
		err = e.Answer(req.ID, req.Stage, req.Text)
		msg = "respuesta enviada"
	case "retry":
		err = e.Retry(req.ID, req.Stage)
		msg = "reintentando " + req.Stage
	case "cancel":
		if req.Stage != "" {
			err = e.CancelStage(req.ID, req.Stage)
			msg = "etapa " + req.Stage + " cancelada"
			break
		}
		err = e.Cancel(req.ID)
		msg = "cancelado"
	case "switch":
		// CLI/dashboard: JSON payload; Telegram: the JSON as text.
		raw := req.Payload
		if len(raw) == 0 {
			raw = json.RawMessage(req.Text)
		}
		var ed plan.StageEdit
		if err = json.Unmarshal(raw, &ed); err == nil {
			err = e.SwitchStage(req.ID, req.Stage, ed, d.checkBackends)
			msg = "etapa " + req.Stage + ": cambio de agente pedido"
		}
	case "edit":
		var ed plan.StageEdit
		if err = json.Unmarshal(req.Payload, &ed); err == nil {
			err = e.EditStage(req.ID, req.Stage, ed, d.checkBackends)
			msg = "etapa " + req.Stage + " actualizada"
			if req.Stage == "" {
				msg = "opciones del plan actualizadas"
			}
		}
	case "delete":
		err = e.Delete(req.ID)
		msg = "plan " + req.ID + " borrado (las branches bc/" + req.ID + "/* quedan)"
	case "clean":
		err = e.Clean(req.ID)
		msg = "worktrees borrados (las branches bc/" + req.ID + "/* quedan)"
	case "step":
		// CLI: JSON payload; dashboard: text "status\nnote".
		var r struct{ Status, Note string }
		if len(req.Payload) == 0 {
			r.Status, r.Note, _ = strings.Cut(req.Text, "\n")
		} else {
			err = json.Unmarshal(req.Payload, &r)
		}
		if err == nil {
			err = e.Step(req.ID, req.Stage, r.Status, r.Note)
			msg = "paso " + req.Stage + ": " + r.Status
		}
	case "handoff":
		err = e.Handoff(req.ID, req.Name)
		msg = "pasos finales enviados"
	case "log":
		var s *plan.State
		if s, err = e.Get(req.ID); err == nil {
			if _, ok := s.Stages[req.Stage]; !ok {
				err = fmt.Errorf("no stage %q in %s", req.Stage, req.ID)
			} else {
				msg = plan.LogPath(s, req.Stage)
			}
		}
	default:
		err = fmt.Errorf("unknown plan action %q", req.Action)
	}
	if err != nil {
		return ipc.Response{Error: err.Error()}
	}
	return ipc.Response{OK: true, Message: msg}
}

// PlanList lists plans (channel.Plans).
func (d *Daemon) PlanList() string { return d.Plans.List() }

// PlanStatus describes a plan (channel.Plans).
func (d *Daemon) PlanStatus(id string) (string, error) { return d.Plans.Status(id) }

// PlanAnswer answers a stage's pending question (channel.Plans).
func (d *Daemon) PlanAnswer(id, stage, text string) error { return d.Plans.Answer(id, stage, text) }

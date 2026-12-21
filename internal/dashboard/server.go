// Package dashboard serves the local web dashboard: a React app embedded in
// the binary plus a small JSON/SSE API over the daemon.
package dashboard

import (
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"log/slog"
	"net"
	"net/http"
	"path/filepath"
	"strings"
	"sync"
	"time"

	"github.com/tomasweigenast/better-code/internal/agent"
	"github.com/tomasweigenast/better-code/internal/ask"
	"github.com/tomasweigenast/better-code/internal/delegation"
	"github.com/tomasweigenast/better-code/internal/events"
	"github.com/tomasweigenast/better-code/internal/globalcfg"
	"github.com/tomasweigenast/better-code/internal/ipc"
	"github.com/tomasweigenast/better-code/internal/live"
	"github.com/tomasweigenast/better-code/internal/plan"
	"github.com/tomasweigenast/better-code/internal/session"
	"github.com/tomasweigenast/better-code/internal/workflow"
)

// Backend is what the dashboard needs from the daemon.
type Backend interface {
	Sessions() []session.Info
	PlanStates() []plan.State
	WorkflowStates() map[string]workflow.State
	Subscribe() (<-chan events.Event, func())
	Attach(id string) (backlog []byte, out <-chan []byte, cancel func(), err error)
	NewSession(dir, name string, cmd []string, rows, cols uint16) (string, error)
	Rename(id, name string) error
	Send(id, text string, enter bool) error
	Raw(id string, b []byte) error
	Resize(id string, rows, cols uint16) error
	Kill(id string) error
	DelegationList() []delegation.Info
	StopDelegation(id string) error
	// SwitchDelegation hands a running (or stalled) check/headless agent's
	// work to another agent.
	SwitchDelegation(id string, to workflow.AgentSpec) error
	// PlanSwitchStage changes a stage's agent (a running one hands its work over).
	PlanSwitchStage(id, stage string, ed plan.StageEdit) (string, error)
	AttachDelegation(id string) (backlog []byte, out <-chan []byte, cancel func(), err error)
	WorkflowAction(id, action, text string) (string, error)
	PlanAction(id, action, stage, text string) (string, error)
	PlanEditStage(id, stage string, ed plan.StageEdit) (string, error)
	// Backends lists the backends (with models and efforts) usable in a plan's
	// project, or in project when plan is empty.
	Backends(plan, project string) ([]agent.BackendInfo, error)
	QuestionList() []ask.Question
	ReplyQuestion(id string, r ask.Reply) error
	OpenInEditor(dir string) (string, error)
	// KillCommand kills the command agent pid has been running since since
	// (its tool call), not the agent.
	KillCommand(pid int, since time.Time, label string) (string, error)
	// LiveStates is what each session is doing right now.
	LiveStates() map[string]live.Session
	Settings
}

// Server is the dashboard HTTP server.
type Server struct {
	b     Backend
	cfg   globalcfg.Dashboard
	log   *slog.Logger
	roots *rootFinder
	// headless output byte counts by plan/stage (bc.plan.output).
	outMu  sync.Mutex
	outLen map[string]uint64
	// Heartbeat is the SSE keep-alive interval.
	Heartbeat time.Duration
	// EventLog is the daemon's events.jsonl, replayed to new event streams.
	EventLog string
}

// New creates a server; Run starts it.
func New(b Backend, cfg globalcfg.Dashboard, log *slog.Logger) *Server {
	return &Server{b: b, cfg: cfg, log: log, roots: newRootFinder(nil), outLen: map[string]uint64{},
		Heartbeat: 20 * time.Second, EventLog: filepath.Join(ipc.Home(), "events.jsonl")}
}

// Run listens until ctx is done. A busy port is reported and returned; the
// caller (the daemon) keeps running without the dashboard.
func (s *Server) Run(ctx context.Context) error {
	ln, err := net.Listen("tcp", s.cfg.Addr())
	if err != nil {
		return fmt.Errorf("dashboard: %w", err)
	}
	srv := &http.Server{Handler: s.Handler(), ReadHeaderTimeout: 10 * time.Second,
		BaseContext: func(net.Listener) context.Context { return ctx }}
	go func() {
		<-ctx.Done()
		sctx, cancel := context.WithTimeout(context.Background(), 2*time.Second)
		defer cancel()
		_ = srv.Shutdown(sctx)
	}()
	go s.countOutput(ctx)
	s.log.Info("dashboard listening", "url", s.cfg.URL())
	if err := srv.Serve(ln); err != nil && !errors.Is(err, http.ErrServerClosed) {
		return err
	}
	return nil
}

// Handler is the full HTTP handler (API + static app), behind the guard.
func (s *Server) Handler() http.Handler {
	mux := http.NewServeMux()
	mux.HandleFunc("GET /api/snapshot", s.snapshot)
	mux.HandleFunc("GET /api/events", s.events)
	mux.HandleFunc("GET /api/sessions/{id}/stream", s.stream)
	mux.HandleFunc("POST /api/sessions", s.newSession)
	mux.HandleFunc("POST /api/sessions/{id}/input", s.input)
	mux.HandleFunc("POST /api/sessions/{id}/send", s.send)
	mux.HandleFunc("POST /api/sessions/{id}/resize", s.resize)
	mux.HandleFunc("POST /api/sessions/{id}/kill", s.kill)
	mux.HandleFunc("POST /api/delegations/{id}/stop", func(w http.ResponseWriter, r *http.Request) {
		reply(w, "", s.b.StopDelegation(r.PathValue("id")))
	})
	mux.HandleFunc("POST /api/delegations/{id}/switch", func(w http.ResponseWriter, r *http.Request) {
		var to workflow.AgentSpec
		if err := decode(r, &to); err != nil {
			httpError(w, http.StatusBadRequest, err.Error())
			return
		}
		reply(w, "agent switch requested", s.b.SwitchDelegation(r.PathValue("id"), to))
	})
	mux.HandleFunc("POST /api/sessions/{id}/rename", s.rename)
	mux.HandleFunc("POST /api/sessions/{id}/workflow", s.workflow)
	mux.HandleFunc("POST /api/plans/{id}/{action}", s.planAction)
	mux.HandleFunc("POST /api/questions/{id}/answer", s.answerQuestion)
	mux.HandleFunc("POST /api/plans/{id}/stages/{stage}", s.editStage)
	mux.HandleFunc("POST /api/plans/{id}/stages/{stage}/switch", func(w http.ResponseWriter, r *http.Request) {
		var ed plan.StageEdit
		if err := decode(r, &ed); err != nil {
			httpError(w, http.StatusBadRequest, err.Error())
			return
		}
		msg, err := s.b.PlanSwitchStage(r.PathValue("id"), r.PathValue("stage"), ed)
		reply(w, msg, err)
	})
	mux.HandleFunc("POST /api/plans/{id}/defaults", s.editStage)
	mux.HandleFunc("POST /api/open", s.openEditor)
	mux.HandleFunc("POST /api/commands/kill", s.killCommand)
	mux.HandleFunc("GET /api/backends", s.backends)
	s.memRoutes(mux)
	s.settingsRoutes(mux)
	mux.HandleFunc("/api/", func(w http.ResponseWriter, r *http.Request) { httpError(w, http.StatusNotFound, "not found") })
	mux.Handle("/", static())
	return s.guard(mux)
}

// guard blocks DNS rebinding (Host must be loopback) and cross-site writes
// (POSTs need the X-BC header, which a cross-origin page cannot send without
// a CORS preflight that is never answered).
func (s *Server) guard(next http.Handler) http.Handler {
	return http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if !s.allowedHost(r.Host) {
			httpError(w, http.StatusForbidden, "forbidden host")
			return
		}
		if r.Method != http.MethodGet && r.Method != http.MethodHead && r.Header.Get("X-BC") != "1" {
			httpError(w, http.StatusForbidden, "missing X-BC header")
			return
		}
		next.ServeHTTP(w, r)
	})
}

func (s *Server) allowedHost(host string) bool {
	h, _, err := net.SplitHostPort(host)
	if err != nil {
		h = host
	}
	h = strings.Trim(h, "[]")
	switch h {
	case "localhost", "127.0.0.1", "::1":
		return true
	}
	// Explicitly configured non-loopback bind (e.g. a LAN address).
	return s.cfg.Bind != "" && h == s.cfg.Bind && s.cfg.Bind != "0.0.0.0" && s.cfg.Bind != "::"
}

func httpError(w http.ResponseWriter, code int, msg string) {
	writeJSON(w, code, map[string]string{"error": msg})
}

func writeJSON(w http.ResponseWriter, code int, v any) {
	w.Header().Set("Content-Type", "application/json")
	w.Header().Set("Cache-Control", "no-store")
	w.WriteHeader(code)
	_ = json.NewEncoder(w).Encode(v)
}

func decode(r *http.Request, v any) error {
	dec := json.NewDecoder(io.LimitReader(r.Body, 1<<20))
	if err := dec.Decode(v); err != nil && !errors.Is(err, io.EOF) {
		return err
	}
	return nil
}

func reply(w http.ResponseWriter, msg string, err error) {
	if err != nil {
		httpError(w, http.StatusBadRequest, err.Error())
		return
	}
	writeJSON(w, http.StatusOK, map[string]any{"ok": true, "message": msg})
}

func (s *Server) snapshot(w http.ResponseWriter, r *http.Request) {
	snap := build(s.b.Sessions(), s.b.PlanStates(), s.b.WorkflowStates(), s.roots.root, s.headlessOutput, s.b.DelegationList(), s.b.QuestionList(), s.b.LiveStates())
	if mb, ok := s.b.(MemoryBackend); ok {
		roots := make([]string, 0, len(snap.Projects))
		for _, p := range snap.Projects {
			roots = append(roots, p.Root)
		}
		pending := mb.MemoryPending(roots)
		for i := range snap.Projects {
			snap.Projects[i].MemoryPending = pending[snap.Projects[i].Root]
		}
		snap.MemoryPending = mb.MemoryProjects()
	}
	if provider, ok := s.b.(interface {
		WorkflowApprovals() map[string]workflow.Approval
	}); ok {
		approvals := provider.WorkflowApprovals()
		for i := range snap.Projects {
			for j := range snap.Projects[i].Agents {
				agent := &snap.Projects[i].Agents[j]
				if approval, ok := approvals[agent.ID]; ok {
					agent.Approval = &approval
				}
			}
		}
	}
	if provider, ok := s.b.(interface{ WorkflowCheckDecisions() map[string]string }); ok {
		decisions := provider.WorkflowCheckDecisions()
		for i := range snap.Projects {
			for j := range snap.Projects[i].Agents {
				agent := &snap.Projects[i].Agents[j]
				if agent.Workflow == string(workflow.AwaitingChecks) {
					agent.CheckDecision = decisions[agent.ID]
				}
			}
		}
	}
	writeJSON(w, http.StatusOK, snap)
}

// countOutput tallies headless stage output so their activity can be drawn.
func (s *Server) countOutput(ctx context.Context) {
	ch, cancel := s.b.Subscribe()
	defer cancel()
	for {
		select {
		case <-ctx.Done():
			return
		case e, ok := <-ch:
			if !ok {
				return
			}
			if e.Name != plan.OutputEvent {
				continue
			}
			var n plan.Notice
			if json.Unmarshal(e.Payload, &n) == nil {
				s.outMu.Lock()
				s.outLen[n.Plan+"/"+n.Stage] += uint64(len(n.Data))
				s.outMu.Unlock()
			}
		}
	}
}

func (s *Server) headlessOutput(planID, stage string) uint64 {
	s.outMu.Lock()
	defer s.outMu.Unlock()
	return s.outLen[planID+"/"+stage]
}

func (s *Server) newSession(w http.ResponseWriter, r *http.Request) {
	var req struct {
		Dir     string   `json:"dir"`
		Name    string   `json:"name"`
		Command []string `json:"command"`
		Rows    uint16   `json:"rows"`
		Cols    uint16   `json:"cols"`
	}
	if err := decode(r, &req); err != nil {
		httpError(w, http.StatusBadRequest, err.Error())
		return
	}
	if req.Dir == "" {
		httpError(w, http.StatusBadRequest, "dir is required")
		return
	}
	id, err := s.b.NewSession(req.Dir, req.Name, req.Command, req.Rows, req.Cols)
	if err != nil {
		httpError(w, http.StatusBadRequest, err.Error())
		return
	}
	writeJSON(w, http.StatusOK, map[string]any{"ok": true, "id": id})
}

func (s *Server) input(w http.ResponseWriter, r *http.Request) {
	b, err := io.ReadAll(io.LimitReader(r.Body, 64<<10))
	if err == nil {
		err = s.b.Raw(r.PathValue("id"), b)
	}
	reply(w, "", err)
}

func (s *Server) send(w http.ResponseWriter, r *http.Request) {
	var req struct {
		Text  string `json:"text"`
		Enter bool   `json:"enter"`
	}
	err := decode(r, &req)
	if err == nil {
		err = s.b.Send(r.PathValue("id"), req.Text, req.Enter)
	}
	reply(w, "", err)
}

func (s *Server) resize(w http.ResponseWriter, r *http.Request) {
	var req struct {
		Rows uint16 `json:"rows"`
		Cols uint16 `json:"cols"`
	}
	err := decode(r, &req)
	if err == nil && (req.Rows == 0 || req.Cols == 0) {
		err = errors.New("rows and cols are required")
	}
	if err == nil {
		err = s.b.Resize(r.PathValue("id"), req.Rows, req.Cols)
	}
	reply(w, "", err)
}

func (s *Server) kill(w http.ResponseWriter, r *http.Request) {
	reply(w, "", s.b.Kill(r.PathValue("id")))
}

func (s *Server) rename(w http.ResponseWriter, r *http.Request) {
	var req struct {
		Name string `json:"name"`
	}
	if err := decode(r, &req); err != nil {
		httpError(w, http.StatusBadRequest, err.Error())
		return
	}
	reply(w, "", s.b.Rename(r.PathValue("id"), req.Name))
}

func (s *Server) workflow(w http.ResponseWriter, r *http.Request) {
	var req struct {
		Action string `json:"action"`
		Text   string `json:"text"`
	}
	if err := decode(r, &req); err != nil {
		httpError(w, http.StatusBadRequest, err.Error())
		return
	}
	switch req.Action {
	case "start", "approve", "reject", "queue-add", "run-checks", "skip-checks":
	default:
		httpError(w, http.StatusBadRequest, fmt.Sprintf("unknown workflow action %q", req.Action))
		return
	}
	msg, err := s.b.WorkflowAction(r.PathValue("id"), req.Action, req.Text)
	reply(w, msg, err)
}

func (s *Server) editStage(w http.ResponseWriter, r *http.Request) {
	var ed plan.StageEdit
	if err := decode(r, &ed); err != nil {
		httpError(w, http.StatusBadRequest, err.Error())
		return
	}
	msg, err := s.b.PlanEditStage(r.PathValue("id"), r.PathValue("stage"), ed)
	reply(w, msg, err)
}

func (s *Server) backends(w http.ResponseWriter, r *http.Request) {
	q := r.URL.Query()
	list, err := s.b.Backends(q.Get("plan"), q.Get("project"))
	if err != nil {
		httpError(w, http.StatusBadRequest, err.Error())
		return
	}
	writeJSON(w, http.StatusOK, map[string]any{"backends": list})
}

func (s *Server) openEditor(w http.ResponseWriter, r *http.Request) {
	var req struct {
		Dir string `json:"dir"`
	}
	if err := decode(r, &req); err != nil {
		httpError(w, http.StatusBadRequest, err.Error())
		return
	}
	msg, err := s.b.OpenInEditor(req.Dir)
	reply(w, msg, err)
}

func (s *Server) killCommand(w http.ResponseWriter, r *http.Request) {
	var req struct {
		PID     int       `json:"pid"`
		Since   time.Time `json:"since"`
		Command string    `json:"command"`
	}
	if err := decode(r, &req); err != nil {
		httpError(w, http.StatusBadRequest, err.Error())
		return
	}
	if req.PID <= 1 || req.Since.IsZero() {
		httpError(w, http.StatusBadRequest, "pid and since are required")
		return
	}
	msg, err := s.b.KillCommand(req.PID, req.Since, req.Command)
	reply(w, msg, err)
}

func (s *Server) answerQuestion(w http.ResponseWriter, r *http.Request) {
	var rep ask.Reply
	if err := decode(r, &rep); err != nil {
		httpError(w, http.StatusBadRequest, err.Error())
		return
	}
	reply(w, "respuesta enviada", s.b.ReplyQuestion(r.PathValue("id"), rep))
}

func (s *Server) planAction(w http.ResponseWriter, r *http.Request) {
	action := r.PathValue("action")
	switch action {
	case "start", "approve", "reject", "retry", "cancel", "answer", "delete", "step", "handoff":
	default:
		httpError(w, http.StatusBadRequest, fmt.Sprintf("unknown plan action %q", action))
		return
	}
	var req struct {
		Stage string `json:"stage"`
		Text  string `json:"text"`
	}
	if err := decode(r, &req); err != nil {
		httpError(w, http.StatusBadRequest, err.Error())
		return
	}
	msg, err := s.b.PlanAction(r.PathValue("id"), action, req.Stage, req.Text)
	reply(w, msg, err)
}

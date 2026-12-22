package dashboard

import (
	"encoding/json"
	"io"
	"net/http"
	"strconv"
	"strings"
)

// MemoryBackend is the optional part of Backend that serves the per-project
// memory (/api/memory). MemoryCall runs one memory action for the project
// whose root is root (ignored by status, enable and disable); payload is the
// action's JSON arguments. MemoryPending gives the pending proposals per
// project root.
type MemoryBackend interface {
	MemoryCall(root, action string, payload json.RawMessage) (any, error)
	MemoryPending(roots []string) map[string]int
	// MemoryProjects is the pending proposals per project root, for all
	// projects with memory.
	MemoryProjects() map[string]int
}

// memCall forwards a request to the memory backend.
func (s *Server) memCall(w http.ResponseWriter, action, root string, payload any) {
	mb, ok := s.b.(MemoryBackend)
	if !ok {
		httpError(w, http.StatusNotFound, "memory is not available")
		return
	}
	var raw json.RawMessage
	if payload != nil {
		b, err := json.Marshal(payload)
		if err != nil {
			httpError(w, http.StatusBadRequest, err.Error())
			return
		}
		raw = b
	}
	out, err := mb.MemoryCall(root, action, raw)
	if err != nil {
		httpError(w, http.StatusBadRequest, err.Error())
		return
	}
	writeJSON(w, http.StatusOK, out)
}

// memBody decodes a request body into a JSON object and returns it with its
// "project" (the project root) taken out.
func memBody(r *http.Request) (map[string]any, string, error) {
	var body map[string]any
	if err := decode(r, &body); err != nil {
		return nil, "", err
	}
	if body == nil {
		body = map[string]any{}
	}
	root, _ := body["project"].(string)
	delete(body, "project")
	return body, root, nil
}

// memAction returns a handler that forwards the JSON body (without project)
// for action. withID adds the {id} path value as "id"; ids adds the body's
// ids list as "ids" (a single id from the path when given).
func (s *Server) memAction(action string, withID bool) http.HandlerFunc {
	return func(w http.ResponseWriter, r *http.Request) {
		body, root, err := memBody(r)
		if err != nil {
			httpError(w, http.StatusBadRequest, err.Error())
			return
		}
		if withID {
			if id := r.PathValue("id"); id != "" {
				if n, err := strconv.ParseInt(id, 10, 64); err == nil {
					body["id"] = n
				} else {
					body["ids"] = []string{id}
				}
			}
		}
		s.memCall(w, action, root, body)
	}
}

// memRoutes registers the /api/memory routes.
func (s *Server) memRoutes(mux *http.ServeMux) {
	mux.HandleFunc("GET /api/memory/status", func(w http.ResponseWriter, r *http.Request) { s.memCall(w, "status", "", nil) })
	mux.HandleFunc("POST /api/memory/enable", func(w http.ResponseWriter, r *http.Request) { s.memCall(w, "enable", "", nil) })
	mux.HandleFunc("POST /api/memory/disable", func(w http.ResponseWriter, r *http.Request) { s.memCall(w, "disable", "", nil) })
	// POST /api/memory/config {extract?, llm_recall?, backend?, model?} validates and saves
	// the memory settings; the answer is the status (GET /api/memory/status).
	mux.HandleFunc("POST /api/memory/config", func(w http.ResponseWriter, r *http.Request) {
		body, err := io.ReadAll(io.LimitReader(r.Body, 1<<16))
		if err != nil || len(body) == 0 {
			httpError(w, http.StatusBadRequest, "send a JSON body: extract, llm_recall, backend or model")
			return
		}
		s.memCall(w, "config", "", json.RawMessage(body))
	})
	// List is always {"hits": [...], "method": ...}: the most recent memories
	// (method "list") or, with q, the search result.
	mux.HandleFunc("GET /api/memory/list", func(w http.ResponseWriter, r *http.Request) {
		q := r.URL.Query()
		limit, _ := strconv.Atoi(q.Get("limit"))
		if qs := strings.TrimSpace(q.Get("q")); qs != "" {
			s.memCall(w, "search", q.Get("project"), map[string]any{"query": qs, "limit": limit, "explicit": true})
			return
		}
		mb, ok := s.b.(MemoryBackend)
		if !ok {
			httpError(w, http.StatusNotFound, "memory is not available")
			return
		}
		out, err := mb.MemoryCall(q.Get("project"), "ls", mustJSON(map[string]any{"limit": limit}))
		if err != nil {
			httpError(w, http.StatusBadRequest, err.Error())
			return
		}
		writeJSON(w, http.StatusOK, map[string]any{"hits": out, "method": "list"})
	})
	mux.HandleFunc("GET /api/memory/activity", func(w http.ResponseWriter, r *http.Request) {
		limit, _ := strconv.Atoi(r.URL.Query().Get("limit"))
		s.memCall(w, "activity", r.URL.Query().Get("project"), map[string]any{"limit": limit})
	})
	mux.HandleFunc("GET /api/memory/proposals", func(w http.ResponseWriter, r *http.Request) {
		s.memCall(w, "proposals", r.URL.Query().Get("project"), map[string]any{"status": r.URL.Query().Get("status")})
	})
	mux.HandleFunc("GET /api/memory/{id}", func(w http.ResponseWriter, r *http.Request) {
		q := r.URL.Query()
		id, err := strconv.ParseInt(r.PathValue("id"), 10, 64)
		if err != nil {
			httpError(w, http.StatusBadRequest, "bad memory id")
			return
		}
		s.memCall(w, "get", q.Get("project"), map[string]any{"id": id, "history": q.Get("history") == "1"})
	})
	mux.HandleFunc("POST /api/memory", s.memAction("add", false))
	// POST /api/memory/scan {project, focus?, backend?, model?}: an agent analyzes the codebase and proposes memories.
	mux.HandleFunc("POST /api/memory/scan", s.memAction("scan", false))
	mux.HandleFunc("POST /api/memory/{id}/update", s.memAction("update", true))
	mux.HandleFunc("POST /api/memory/{id}/pin", s.memAction("pin", true))
	mux.HandleFunc("POST /api/memory/{id}/delete", s.memAction("rm", true))
	mux.HandleFunc("POST /api/memory/proposals/approve", s.memAction("approve", false))
	mux.HandleFunc("POST /api/memory/proposals/reject", s.memAction("reject", false))
	mux.HandleFunc("POST /api/memory/proposals/{id}/approve", s.memApproveOne("approve"))
	mux.HandleFunc("POST /api/memory/proposals/{id}/reject", s.memApproveOne("reject"))
	mux.HandleFunc("POST /api/memory/proposals/{id}/edit", s.memEditProposal)
}

// memApproveOne approves or rejects one proposal from the path.
func (s *Server) memApproveOne(action string) http.HandlerFunc {
	return func(w http.ResponseWriter, r *http.Request) {
		body, root, err := memBody(r)
		if err != nil {
			httpError(w, http.StatusBadRequest, err.Error())
			return
		}
		body["ids"] = []string{r.PathValue("id")}
		s.memCall(w, action, root, body)
	}
}

// memEditProposal changes a pending proposal; the body is {project, edit}.
func (s *Server) memEditProposal(w http.ResponseWriter, r *http.Request) {
	var body struct {
		Project string          `json:"project"`
		Edit    json.RawMessage `json:"edit"`
	}
	if err := decode(r, &body); err != nil {
		httpError(w, http.StatusBadRequest, err.Error())
		return
	}
	var edit any
	if len(body.Edit) > 0 {
		_ = json.Unmarshal(body.Edit, &edit)
	}
	s.memCall(w, "edit", body.Project, map[string]any{"ids": []string{r.PathValue("id")}, "edit": edit})
}

// mustJSON marshals v for a memory call (the values are plain maps).
func mustJSON(v any) json.RawMessage {
	b, _ := json.Marshal(v)
	return b
}

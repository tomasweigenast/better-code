package memory

import (
	"encoding/json"
	"fmt"
	"net"
	"net/http"
	"os"
	"os/signal"
	"path/filepath"
	"strconv"
	"strings"
	"sync"
	"syscall"
	"testing"
	"time"
)

// fakeEngram is an in-process stand-in for `engram serve` with the behaviour
// the evaluation measured: project-owned sessions, operation id replay,
// expected_project checks, soft delete and silent-free errors.
type fakeEngram struct {
	mu       sync.Mutex
	nextID   int64
	sessions map[string]string // session id -> project
	ended    map[string]bool
	projects map[string]bool
	obs      map[int64]*fakeObs
	ops      map[string]int64
	// down makes every request fail with 503 (an engram that is up but broken).
	down bool
}

type fakeObs struct {
	ID        int64
	Project   string
	Type      string
	Title     string
	Content   string
	Tool      string
	TopicKey  string
	Revision  int
	Deleted   bool
	Pinned    bool
	CreatedAt string
	UpdatedAt string
}

func newFakeEngram() *fakeEngram {
	return &fakeEngram{sessions: map[string]string{}, ended: map[string]bool{}, projects: map[string]bool{},
		obs: map[int64]*fakeObs{}, ops: map[string]int64{}}
}

// serve listens on sock and returns the server; close it to stop.
func (f *fakeEngram) serve(t *testing.T, sock string) *http.Server {
	t.Helper()
	_ = os.Remove(sock)
	ln, err := net.Listen("unix", sock)
	if err != nil {
		t.Fatal(err)
	}
	srv := &http.Server{Handler: http.HandlerFunc(f.handle)}
	go func() { _ = srv.Serve(ln) }()
	t.Cleanup(func() { _ = srv.Close() })
	return srv
}

func writeErr(w http.ResponseWriter, status int, code, msg string) {
	w.Header().Set("Content-Type", "application/json")
	w.WriteHeader(status)
	m := map[string]any{"error": msg}
	if code != "" {
		m["code"] = code
	}
	_ = json.NewEncoder(w).Encode(m)
}

func writeOK(w http.ResponseWriter, status int, v any) {
	w.Header().Set("Content-Type", "application/json")
	w.WriteHeader(status)
	_ = json.NewEncoder(w).Encode(v)
}

func (f *fakeEngram) obsJSON(o *fakeObs) map[string]any {
	m := map[string]any{"id": o.ID, "sync_id": fmt.Sprintf("obs-%d", o.ID), "session_id": "", "type": o.Type,
		"title": o.Title, "content": o.Content, "project": o.Project, "scope": "project", "revision_count": o.Revision,
		"duplicate_count": 1, "created_at": o.CreatedAt, "updated_at": o.UpdatedAt}
	if o.Tool != "" {
		m["tool_name"] = o.Tool
	}
	if o.TopicKey != "" {
		m["topic_key"] = o.TopicKey
	}
	if o.Deleted {
		m["deleted_at"] = o.UpdatedAt
	}
	return m
}

func (f *fakeEngram) now() string { return time.Now().UTC().Format("2006-01-02 15:04:05.000000") }

func (f *fakeEngram) handle(w http.ResponseWriter, r *http.Request) {
	f.mu.Lock()
	defer f.mu.Unlock()
	if f.down {
		writeErr(w, http.StatusServiceUnavailable, "", "down")
		return
	}
	path := r.URL.Path
	q := r.URL.Query()
	switch {
	case r.Method == http.MethodGet && path == "/health":
		writeOK(w, 200, map[string]any{"status": "ok", "service": "engram", "version": "fake"})
	case r.Method == http.MethodPost && path == "/sessions":
		var b struct {
			ID      string `json:"id"`
			Project string `json:"project"`
			Resume  bool   `json:"resume"`
		}
		_ = json.NewDecoder(r.Body).Decode(&b)
		if f.ended[b.ID] && !b.Resume {
			writeErr(w, 409, "session_already_ended", "session already ended")
			return
		}
		id := b.ID
		if f.ended[b.ID] {
			id = b.ID + ":resume:" + strconv.Itoa(len(f.sessions)+1)
		}
		if owner, ok := f.sessions[b.ID]; ok && owner != b.Project {
			writeErr(w, 409, "session_project_conflict", "owned by another project")
			return
		}
		f.sessions[id] = b.Project
		f.projects[b.Project] = true
		writeOK(w, 201, map[string]string{"id": id, "status": "created"})
	case r.Method == http.MethodPost && path == "/sessions/end":
		writeOK(w, 200, map[string]string{"status": "completed"})
	case r.Method == http.MethodPost && path == "/observations":
		var b struct {
			SessionID string `json:"session_id"`
			Project   string `json:"project"`
			Type      string `json:"type"`
			Title     string `json:"title"`
			Content   string `json:"content"`
			ToolName  string `json:"tool_name"`
			TopicKey  string `json:"topic_key"`
			OpID      string `json:"operation_id"`
		}
		_ = json.NewDecoder(r.Body).Decode(&b)
		if owner, ok := f.sessions[b.SessionID]; !ok {
			writeErr(w, 404, "", "session not found")
			return
		} else if owner != b.Project {
			writeErr(w, 400, "session_project_mismatch", "session project does not match requested project")
			return
		}
		if b.OpID != "" {
			if id, ok := f.ops[b.OpID]; ok {
				writeOK(w, 201, map[string]any{"id": id, "status": "saved"})
				return
			}
		}
		if b.TopicKey != "" {
			for _, o := range f.obs {
				if o.Project == b.Project && o.TopicKey == b.TopicKey && !o.Deleted {
					o.Type, o.Title, o.Content, o.Tool = b.Type, b.Title, b.Content, b.ToolName
					o.Revision++
					o.UpdatedAt = f.now()
					writeOK(w, 201, map[string]any{"id": o.ID, "status": "saved"})
					return
				}
			}
		}
		f.nextID++
		o := &fakeObs{ID: f.nextID, Project: b.Project, Type: b.Type, Title: b.Title, Content: b.Content,
			Tool: b.ToolName, TopicKey: b.TopicKey, Revision: 1, CreatedAt: f.now(), UpdatedAt: f.now()}
		f.obs[o.ID] = o
		f.projects[b.Project] = true
		if b.OpID != "" {
			f.ops[b.OpID] = o.ID
		}
		writeOK(w, 201, map[string]any{"id": o.ID, "status": "saved"})
	case r.Method == http.MethodGet && path == "/observations/recent":
		proj := q.Get("project")
		if !f.projects[proj] {
			writeErr(w, 404, "unknown_project", "project not found")
			return
		}
		limit, _ := strconv.Atoi(q.Get("limit"))
		var out []map[string]any
		for id := int64(f.nextID); id >= 1; id-- {
			if o, ok := f.obs[id]; ok && o.Project == proj && !o.Deleted {
				out = append(out, f.obsJSON(o))
				if limit > 0 && len(out) >= limit {
					break
				}
			}
		}
		writeOK(w, 200, out)
	case r.Method == http.MethodGet && path == "/search":
		proj := q.Get("project")
		if !f.projects[proj] {
			writeErr(w, 404, "unknown_project", "project not found")
			return
		}
		terms := strings.Fields(strings.ToLower(q.Get("q")))
		anyMode := q.Get("match_mode") == "any"
		var out []map[string]any
		for id := int64(f.nextID); id >= 1; id-- {
			o, ok := f.obs[id]
			if !ok || o.Project != proj || o.Deleted {
				continue
			}
			text := strings.ToLower(o.Title + " " + o.Content + " " + o.TopicKey)
			hits := 0
			for _, t := range terms {
				if strings.Contains(text, t) {
					hits++
				}
			}
			if (anyMode && hits > 0) || (!anyMode && hits == len(terms) && len(terms) > 0) {
				m := f.obsJSON(o)
				m["rank"] = -float64(hits) - 1
				out = append(out, m)
			}
		}
		limit, _ := strconv.Atoi(q.Get("limit"))
		if limit > 0 && len(out) > limit {
			out = out[:limit]
		}
		writeOK(w, 200, out)
	case strings.HasPrefix(path, "/observations/"):
		rest := strings.TrimPrefix(path, "/observations/")
		if strings.HasSuffix(rest, "/pin") {
			id, _ := strconv.ParseInt(strings.TrimSuffix(rest, "/pin"), 10, 64)
			if o, ok := f.obs[id]; ok {
				o.Pinned = r.Method == http.MethodPut
				writeOK(w, 200, map[string]any{"id": id, "pinned": o.Pinned})
				return
			}
			writeErr(w, 404, "", "not found")
			return
		}
		id, err := strconv.ParseInt(rest, 10, 64)
		if err != nil {
			writeErr(w, 404, "", "bad id")
			return
		}
		o, ok := f.obs[id]
		if !ok || o.Deleted {
			writeErr(w, 404, "", "observation not found")
			return
		}
		switch r.Method {
		case http.MethodGet:
			writeOK(w, 200, f.obsJSON(o))
		case http.MethodPatch, http.MethodDelete:
			if q.Get("expected_project") != o.Project || q.Get("expected_project") == "" {
				writeErr(w, 409, "", "expected_project does not match observation owner")
				return
			}
			if r.Method == http.MethodDelete {
				o.Deleted = true
				writeOK(w, 200, map[string]any{"status": "deleted", "id": id})
				return
			}
			var b map[string]any
			_ = json.NewDecoder(r.Body).Decode(&b)
			if v, ok := b["title"].(string); ok {
				o.Title = v
			}
			if v, ok := b["content"].(string); ok {
				o.Content = v
			}
			if v, ok := b["type"].(string); ok {
				o.Type = v
			}
			if v, ok := b["topic_key"].(string); ok {
				o.TopicKey = v
			}
			o.Revision++
			o.UpdatedAt = f.now()
			writeOK(w, 200, f.obsJSON(o))
		}
	default:
		writeErr(w, 404, "", "no route "+path)
	}
}

// engramMain is the fake engram process used by supervisor tests: the test
// binary re-executes itself with BC_TEST_FAKE_ENGRAM=1 and serves until it is
// signalled.
func engramMain() {
	sock := os.Getenv("ENGRAM_SOCKET")
	_ = os.Remove(sock)
	ln, err := net.Listen("unix", sock)
	if err != nil {
		fmt.Fprintln(os.Stderr, err)
		os.Exit(1)
	}
	f := newFakeEngram()
	srv := &http.Server{Handler: http.HandlerFunc(f.handle)}
	go func() { _ = srv.Serve(ln) }()
	sig := make(chan os.Signal, 1)
	signal.Notify(sig, syscall.SIGTERM, syscall.SIGINT)
	<-sig
	_ = srv.Close()
	_ = os.Remove(sock)
	os.Exit(0)
}

func TestMain(m *testing.M) {
	if os.Getenv("BC_TEST_FAKE_ENGRAM") == "1" {
		engramMain()
	}
	os.Exit(m.Run())
}

// shortHome returns a short temporary BC_HOME (Unix socket paths are limited).
func shortHome(t *testing.T) string {
	t.Helper()
	dir := filepath.Join(os.TempDir(), "bcm-"+strconv.FormatInt(time.Now().UnixNano()%1e9, 36))
	if err := os.MkdirAll(dir, 0o700); err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { _ = os.RemoveAll(dir) })
	return dir
}

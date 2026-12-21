package memory

import (
	"bytes"
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"net"
	"net/http"
	"net/url"
	"strconv"
	"strings"
	"sync"
	"time"
)

// Engram is the Store that talks to `engram serve` over its Unix socket.
//
// Each bc project is an engram project of the same name, written through an
// isolated, project-owned session (bc-<project>). Engram has no per-project
// read filter on GET /observations/{id}, so bc checks ownership itself.
type Engram struct {
	sock string
	http *http.Client

	mu       sync.Mutex
	sessions map[string]string // project -> engram session id
}

// NewEngram returns a client for the engram socket at sock.
func NewEngram(sock string) *Engram {
	tr := &http.Transport{
		DialContext: func(ctx context.Context, _, _ string) (net.Conn, error) {
			var d net.Dialer
			return d.DialContext(ctx, "unix", sock)
		},
		MaxIdleConnsPerHost: 8,
		IdleConnTimeout:     30 * time.Second,
	}
	return &Engram{sock: sock, http: &http.Client{Transport: tr, Timeout: 30 * time.Second}, sessions: map[string]string{}}
}

// apiError is a non-2xx answer from engram.
type apiError struct {
	Status int
	Code   string
	Msg    string
}

func (e *apiError) Error() string {
	if e.Msg == "" {
		return fmt.Sprintf("engram: HTTP %d", e.Status)
	}
	return fmt.Sprintf("engram: HTTP %d: %s", e.Status, e.Msg)
}

// isNotFound reports an engram 404 (unknown project or observation).
func isNotFound(err error) bool {
	var ae *apiError
	return errors.As(err, &ae) && ae.Status == http.StatusNotFound
}

// do sends one request and decodes a 2xx body into out. Transport failures
// (a restarting engram, a dropped connection under load) are retried with a
// short backoff; the caller must only ask for retries on requests that are
// safe to repeat (saves carry an operation id).
func (e *Engram) do(ctx context.Context, method, path string, in, out any, retry bool) error {
	var body []byte
	if in != nil {
		var err error
		if body, err = json.Marshal(in); err != nil {
			return err
		}
	}
	attempts := 1
	if retry {
		attempts = 4
	}
	var err error
	for i := 0; i < attempts; i++ {
		if i > 0 {
			select {
			case <-ctx.Done():
				return ctx.Err()
			case <-time.After(time.Duration(50<<(i-1)) * time.Millisecond):
			}
		}
		var status int
		var raw []byte
		status, raw, err = e.roundTrip(ctx, method, path, body)
		if err != nil {
			if ctx.Err() != nil {
				return ctx.Err()
			}
			continue // transport error: retry
		}
		if status < 200 || status > 299 {
			return apiErrorFrom(status, raw)
		}
		if out != nil && len(raw) > 0 {
			if err := json.Unmarshal(raw, out); err != nil {
				return fmt.Errorf("engram: bad response to %s %s: %w", method, path, err)
			}
		}
		return nil
	}
	return fmt.Errorf("%w: %v", ErrUnavailable, err)
}

func (e *Engram) roundTrip(ctx context.Context, method, path string, body []byte) (int, []byte, error) {
	req, err := http.NewRequestWithContext(ctx, method, "http://engram"+path, bytes.NewReader(body))
	if err != nil {
		return 0, nil, err
	}
	if body != nil {
		req.Header.Set("Content-Type", "application/json")
	}
	resp, err := e.http.Do(req)
	if err != nil {
		return 0, nil, err
	}
	defer resp.Body.Close()
	raw, err := io.ReadAll(io.LimitReader(resp.Body, 8<<20))
	if err != nil {
		return 0, nil, err
	}
	return resp.StatusCode, raw, nil
}

func apiErrorFrom(status int, raw []byte) error {
	ae := &apiError{Status: status}
	var m struct {
		Error string `json:"error"`
		Code  string `json:"code"`
	}
	if json.Unmarshal(raw, &m) == nil {
		ae.Msg, ae.Code = m.Error, m.Code
	}
	return ae
}

// wireObs is an observation as engram sends it.
type wireObs struct {
	ID            int64          `json:"id"`
	SessionID     string         `json:"session_id"`
	Type          string         `json:"type"`
	Title         string         `json:"title"`
	Content       string         `json:"content"`
	ToolName      *string        `json:"tool_name"`
	Project       *string        `json:"project"`
	TopicKey      *string        `json:"topic_key"`
	RevisionCount int            `json:"revision_count"`
	Rank          *float64       `json:"rank"`
	CreatedAt     string         `json:"created_at"`
	UpdatedAt     string         `json:"updated_at"`
	DeletedAt     *string        `json:"deleted_at"`
	History       []wireRevision `json:"history"`
}

type wireRevision struct {
	Title     string `json:"title"`
	Content   string `json:"content"`
	Type      string `json:"type"`
	UpdatedAt string `json:"updated_at"`
	CreatedAt string `json:"created_at"`
}

// toMemory converts an engram observation; project is its bc project.
func (o wireObs) toMemory(project string) Memory {
	m := Memory{ID: o.ID, Project: project, Type: o.Type, Title: o.Title, Content: o.Content,
		Revision: o.RevisionCount, CreatedAt: parseTime(o.CreatedAt), UpdatedAt: parseTime(o.UpdatedAt)}
	if o.TopicKey != nil {
		m.TopicKey = *o.TopicKey
	}
	p := decodeProvenance("")
	if o.ToolName != nil {
		p = decodeProvenance(*o.ToolName)
	}
	m.Author, m.Stage, m.Role, m.Plan, m.Source = p.Author, p.Stage, p.Role, p.Plan, p.Source
	for _, h := range o.History {
		created := h.UpdatedAt
		if created == "" {
			created = h.CreatedAt
		}
		m.History = append(m.History, Revision{Title: h.Title, Content: h.Content, Type: h.Type, UpdatedAt: parseTime(created)})
	}
	return m
}

func parseTime(s string) time.Time {
	for _, layout := range []string{"2006-01-02 15:04:05.999999999-07:00", "2006-01-02 15:04:05.999999999", time.RFC3339Nano} {
		if t, err := time.ParseInLocation(layout, s, time.UTC); err == nil {
			return t
		}
	}
	return time.Time{}
}

// session returns the engram session of project, registering it on first use.
func (e *Engram) session(ctx context.Context, project string) (string, error) {
	e.mu.Lock()
	defer e.mu.Unlock()
	if id, ok := e.sessions[project]; ok {
		return id, nil
	}
	id := "bc-" + project
	body := map[string]any{"id": id, "project": project, "ownership_mode": "project_owned", "isolated": true}
	var ack struct {
		ID string `json:"id"`
	}
	err := e.do(ctx, http.MethodPost, "/sessions", body, &ack, true)
	var ae *apiError
	if errors.As(err, &ae) && ae.Code == "session_already_ended" {
		// Register the ended session again under a new id (engram resumes it).
		body["resume"] = true
		ack.ID = ""
		err = e.do(ctx, http.MethodPost, "/sessions", body, &ack, true)
	}
	if err != nil {
		return "", err
	}
	if ack.ID == "" {
		ack.ID = id
	}
	e.sessions[project] = ack.ID
	return ack.ID, nil
}

// forgetSession drops a cached session id (engram restarted or the session
// ended), so the next save registers it again.
func (e *Engram) forgetSession(project string) {
	e.mu.Lock()
	delete(e.sessions, project)
	e.mu.Unlock()
}

// Save implements Store.
func (e *Engram) Save(ctx context.Context, project string, d Draft, opID string) (Memory, error) {
	for attempt := 0; ; attempt++ {
		sid, err := e.session(ctx, project)
		if err != nil {
			return Memory{}, err
		}
		body := map[string]any{"session_id": sid, "project": project, "type": d.Type, "title": d.Title,
			"content": d.Content, "tool_name": d.Prov.encode()}
		if d.TopicKey != "" {
			body["topic_key"] = d.TopicKey
		}
		if opID != "" {
			body["operation_id"] = opID
		}
		var ack struct {
			ID int64 `json:"id"`
		}
		// Only a save that can be replayed safely (operation id or topic key) is retried.
		retry := opID != "" || d.TopicKey != ""
		err = e.do(ctx, http.MethodPost, "/observations", body, &ack, retry)
		if err != nil && attempt == 0 && sessionGone(err) {
			e.forgetSession(project)
			continue
		}
		if err != nil {
			return Memory{}, err
		}
		return e.Get(ctx, project, ack.ID, false)
	}
}

// sessionGone reports an error that means the cached session is no longer
// registered (engram restarted with a fresh store, or it ended).
func sessionGone(err error) bool {
	var ae *apiError
	if !errors.As(err, &ae) {
		return false
	}
	return ae.Status == http.StatusNotFound && strings.Contains(ae.Msg, "session") ||
		ae.Status == http.StatusBadRequest && strings.Contains(ae.Msg, "session_id")
}

// Search implements Store.
func (e *Engram) Search(ctx context.Context, project, query string, mode MatchMode, limit int) ([]Hit, error) {
	q := url.Values{}
	q.Set("q", query)
	q.Set("project", project)
	q.Set("limit", strconv.Itoa(limit))
	q.Set("match_mode", string(mode))
	var rows []wireObs
	if err := e.do(ctx, http.MethodGet, "/search?"+q.Encode(), nil, &rows, true); err != nil {
		if isNotFound(err) {
			return nil, nil // the project has no memories yet
		}
		return nil, err
	}
	hits := make([]Hit, 0, len(rows))
	for _, r := range rows {
		h := Hit{Memory: r.toMemory(project)}
		if r.Rank != nil {
			h.Score = -*r.Rank
		}
		hits = append(hits, h)
	}
	return hits, nil
}

// Recent implements Store.
func (e *Engram) Recent(ctx context.Context, project string, limit int) ([]Memory, error) {
	q := url.Values{}
	q.Set("project", project)
	q.Set("limit", strconv.Itoa(limit))
	var rows []wireObs
	if err := e.do(ctx, http.MethodGet, "/observations/recent?"+q.Encode(), nil, &rows, true); err != nil {
		if isNotFound(err) {
			return nil, nil
		}
		return nil, err
	}
	out := make([]Memory, 0, len(rows))
	for _, r := range rows {
		out = append(out, r.toMemory(project))
	}
	return out, nil
}

// Get implements Store.
func (e *Engram) Get(ctx context.Context, project string, id int64, withHistory bool) (Memory, error) {
	path := "/observations/" + strconv.FormatInt(id, 10)
	if withHistory {
		path += "?include_history=true"
	}
	var o wireObs
	if err := e.do(ctx, http.MethodGet, path, nil, &o, true); err != nil {
		if isNotFound(err) {
			return Memory{}, ErrNotFound
		}
		return Memory{}, err
	}
	if o.Project == nil || *o.Project != project || o.DeletedAt != nil {
		return Memory{}, ErrNotFound
	}
	return o.toMemory(project), nil
}

// Update implements Store.
func (e *Engram) Update(ctx context.Context, project string, id int64, p Patch) (Memory, error) {
	if _, err := e.Get(ctx, project, id, false); err != nil {
		return Memory{}, err
	}
	body := map[string]any{}
	if p.Type != nil {
		body["type"] = *p.Type
	}
	if p.Title != nil {
		body["title"] = *p.Title
	}
	if p.Content != nil {
		body["content"] = *p.Content
	}
	if p.TopicKey != nil {
		body["topic_key"] = *p.TopicKey
	}
	path := fmt.Sprintf("/observations/%d?expected_project=%s", id, url.QueryEscape(project))
	if err := e.do(ctx, http.MethodPatch, path, body, nil, false); err != nil {
		return Memory{}, mapOwnerError(err)
	}
	return e.Get(ctx, project, id, false)
}

// Delete implements Store.
func (e *Engram) Delete(ctx context.Context, project string, id int64, hard bool) error {
	if _, err := e.Get(ctx, project, id, false); err != nil {
		return err
	}
	path := fmt.Sprintf("/observations/%d?expected_project=%s", id, url.QueryEscape(project))
	if hard {
		path += "&hard=true"
	}
	return mapOwnerError(e.do(ctx, http.MethodDelete, path, nil, nil, false))
}

// Pin implements Store.
func (e *Engram) Pin(ctx context.Context, project string, id int64, pinned bool) error {
	if _, err := e.Get(ctx, project, id, false); err != nil {
		return err
	}
	method := http.MethodPut
	if !pinned {
		method = http.MethodDelete
	}
	return e.do(ctx, method, fmt.Sprintf("/observations/%d/pin", id), nil, nil, false)
}

// mapOwnerError turns engram's 409 (wrong expected_project) into ErrNotFound.
func mapOwnerError(err error) error {
	var ae *apiError
	if errors.As(err, &ae) && ae.Status == http.StatusConflict {
		return ErrNotFound
	}
	if isNotFound(err) {
		return ErrNotFound
	}
	return err
}

// Health implements Store.
func (e *Engram) Health(ctx context.Context) error {
	var h struct {
		Status string `json:"status"`
	}
	if err := e.do(ctx, http.MethodGet, "/health", nil, &h, false); err != nil {
		return err
	}
	if h.Status != "ok" {
		return fmt.Errorf("engram health: %q", h.Status)
	}
	return nil
}

// Close implements Store.
func (e *Engram) Close() error {
	e.http.CloseIdleConnections()
	return nil
}

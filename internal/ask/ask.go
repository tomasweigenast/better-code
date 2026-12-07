// Package ask is the registry of questions agents ask the user with `bc ask`.
//
// Any agent that can run a command can ask: the question is shown in the
// dashboard, Telegram and `bc questions`, and the asking command blocks until
// the user answers (`bc answer`, the dashboard, Telegram /answer or
// `bc plan answer`). This does not depend on how each agent's tool reports
// questions or asks for permissions.
package ask

import (
	"context"
	"errors"
	"fmt"
	"sort"
	"strings"
	"sync"
	"time"
)

// Question is one question from an agent.
type Question struct {
	ID string `json:"id"`
	// Where it comes from: a plan stage, a session, or both. Role is the
	// delegate role when a headless agent asks (e.g. merge).
	Plan    string `json:"plan,omitempty"`
	Stage   string `json:"stage,omitempty"`
	Session string `json:"session,omitempty"`
	Role    string `json:"role,omitempty"`
	Dir     string `json:"dir,omitempty"`
	Project string `json:"project,omitempty"`

	Text string `json:"text"`
	// Kind is input (default), single or multi. Choice questions list
	// Options and the index of the one the agent recommends.
	Kind        string   `json:"kind,omitempty"`
	Options     []string `json:"options,omitempty"`
	Recommended int      `json:"recommended"`

	Asked    time.Time `json:"asked"`
	Reply    *Reply    `json:"reply,omitempty"`
	Answer   string    `json:"answer,omitempty"`
	Answered time.Time `json:"answered,omitempty"`
	// Cancelled is set when the asker went away (stage cancelled, session
	// exited) before an answer arrived.
	Cancelled bool `json:"cancelled,omitempty"`
}

// Pending reports whether the question still waits for an answer.
func (q Question) Pending() bool { return q.Answered.IsZero() && !q.Cancelled }

// ErrCancelled is returned by Wait when the question was cancelled.
var ErrCancelled = errors.New("pregunta cancelada")

// keepClosed is how many answered/cancelled questions are kept, so a
// `bc ask --wait` that reconnects late still gets its answer.
const keepClosed = 200

type entry struct {
	q    Question
	done chan struct{} // closed when answered or cancelled
}

// Registry holds the questions. The zero value is not usable; use New.
type Registry struct {
	mu       sync.Mutex
	n        int
	qs       map[string]*entry
	now      func() time.Time
	OnChange func(Question) // called (outside the lock) on ask, answer and cancel
}

// New returns an empty registry.
func New() *Registry { return &Registry{qs: map[string]*entry{}, now: time.Now} }

// Ask registers q (ID and Asked are filled in) and returns it.
func (r *Registry) Ask(q Question) Question {
	q.Text = strings.TrimSpace(q.Text)
	r.mu.Lock()
	r.n++
	q.ID = fmt.Sprintf("q%d", r.n)
	q.Asked = r.now()
	r.qs[q.ID] = &entry{q: q, done: make(chan struct{})}
	r.mu.Unlock()
	r.changed(q)
	return q
}

// Wait blocks until the question is answered (returning the answer), is
// cancelled, or ctx ends.
func (r *Registry) Wait(ctx context.Context, id string) (string, error) {
	r.mu.Lock()
	e, ok := r.qs[id]
	r.mu.Unlock()
	if !ok {
		return "", fmt.Errorf("no hay pregunta %q", id)
	}
	select {
	case <-e.done:
	case <-ctx.Done():
		return "", ctx.Err()
	}
	r.mu.Lock()
	q := e.q
	r.mu.Unlock()
	if q.Cancelled {
		return "", ErrCancelled
	}
	return q.Answer, nil
}

// Answer answers a pending question with plain text (see ParseReply).
func (r *Registry) Answer(id, text string) (Question, error) {
	q, ok := r.Get(id)
	if !ok {
		return Question{}, fmt.Errorf("no hay pregunta %q", id)
	}
	return r.Reply(id, q.ParseReply(text))
}

// Reply answers a pending question with a structured reply.
func (r *Registry) Reply(id string, rep Reply) (Question, error) {
	r.mu.Lock()
	e, ok := r.qs[id]
	if !ok {
		r.mu.Unlock()
		return Question{}, fmt.Errorf("no hay pregunta %q", id)
	}
	if !e.q.Pending() {
		r.mu.Unlock()
		return e.q, fmt.Errorf("la pregunta %s ya no espera respuesta", id)
	}
	text, err := e.q.Render(rep)
	if err != nil {
		r.mu.Unlock()
		return e.q, err
	}
	e.q.Answer, e.q.Answered, e.q.Reply = text, r.now(), &rep
	close(e.done)
	q := e.q
	r.prune()
	r.mu.Unlock()
	r.changed(q)
	return q, nil
}

// Cancel cancels every pending question that match selects.
func (r *Registry) Cancel(match func(Question) bool) {
	var out []Question
	r.mu.Lock()
	for _, e := range r.qs {
		if e.q.Pending() && match(e.q) {
			e.q.Cancelled = true
			close(e.done)
			out = append(out, e.q)
		}
	}
	r.prune()
	r.mu.Unlock()
	for _, q := range out {
		r.changed(q)
	}
}

// Find returns the oldest pending question that match selects.
func (r *Registry) Find(match func(Question) bool) (Question, bool) {
	for _, q := range r.Pending() {
		if match(q) {
			return q, true
		}
	}
	return Question{}, false
}

// Get returns a question by id.
func (r *Registry) Get(id string) (Question, bool) {
	r.mu.Lock()
	defer r.mu.Unlock()
	e, ok := r.qs[id]
	if !ok {
		return Question{}, false
	}
	return e.q, true
}

// Pending lists the questions waiting for an answer, oldest first.
func (r *Registry) Pending() []Question {
	r.mu.Lock()
	var out []Question
	for _, e := range r.qs {
		if e.q.Pending() {
			out = append(out, e.q)
		}
	}
	r.mu.Unlock()
	sort.Slice(out, func(i, j int) bool { return out[i].Asked.Before(out[j].Asked) })
	return out
}

// prune drops the oldest closed questions beyond keepClosed. Locked.
func (r *Registry) prune() {
	var closed []*entry
	for _, e := range r.qs {
		if !e.q.Pending() {
			closed = append(closed, e)
		}
	}
	if len(closed) <= keepClosed {
		return
	}
	sort.Slice(closed, func(i, j int) bool { return closed[i].q.Asked.Before(closed[j].q.Asked) })
	for _, e := range closed[:len(closed)-keepClosed] {
		delete(r.qs, e.q.ID)
	}
}

func (r *Registry) changed(q Question) {
	if r.OnChange != nil {
		r.OnChange(q)
	}
}

// Package delegation tracks `bc delegate` runs reported to the daemon, so the
// dashboard can show them as child agents of the session that launched them.
package delegation

import (
	"bytes"
	"encoding/json"
	"sort"
	"sync"
	"time"

	"github.com/tomasweigenast/better-code/internal/events"
)

// Event names. EventName is logged; OutputEvent is broadcast only.
const (
	EventName   = "bc.delegate"
	OutputEvent = "bc.delegate.output"
)

const (
	// RecentMax is how many finished delegations are kept.
	RecentMax = 50
	// BufferMax bounds the per-delegation output buffer.
	BufferMax = 256 << 10
	// StaleAfter ends a running delegation that went silent (CLI killed).
	StaleAfter = 45 * time.Minute
	// BriefMax and AnswerMax truncate the text carried in events.
	BriefMax  = 2000
	AnswerMax = 4000
)

// Info is one delegation.
type Info struct {
	ID        string    `json:"id"`
	Role      string    `json:"role"`
	Backend   string    `json:"backend"`
	Model     string    `json:"model,omitempty"`
	Effort    string    `json:"effort,omitempty"`
	Brief     string    `json:"brief,omitempty"`
	Dir       string    `json:"dir,omitempty"`
	Parent    string    `json:"parent,omitempty"` // session that launched it
	Started   time.Time `json:"started"`
	Ended     time.Time `json:"ended,omitzero"`
	Running   bool      `json:"running"`
	Stoppable bool      `json:"stoppable,omitempty"`
	OK        bool      `json:"ok,omitempty"`
	Error     string    `json:"error,omitempty"`
	Answer    string    `json:"answer,omitempty"`
	Output    uint64    `json:"output"` // bytes of output so far
	// Workflow steps only: Group is the step group (0-based), Round the fix
	// round it checked (0 = first pass), Verdict ok|fix|fail once ended.
	Group   int    `json:"group,omitempty"`
	Round   int    `json:"round,omitempty"`
	Verdict string `json:"verdict,omitempty"`
	// Waiting is set while a stalled run waits for the user to pick the
	// agent that takes over (the reason it stopped).
	Waiting string `json:"waiting,omitempty"`
	// Switches lists the agent changes of the run ("a → b: reason").
	Switches []string `json:"switches,omitempty"`
}

// Notice is the payload of EventName.
type Notice struct {
	Action string `json:"action"` // start | update | end
	Info
}

// Chunk is the payload of OutputEvent.
type Chunk struct {
	ID   string `json:"id"`
	Data string `json:"data"`
}

// Truncate cuts s to at most n bytes (on a rune boundary), marking the cut.
func Truncate(s string, n int) string {
	if len(s) <= n {
		return s
	}
	for n > 0 && s[n]&0xC0 == 0x80 {
		n--
	}
	return s[:n] + "…"
}

type entry struct {
	info Info
	buf  []byte
	last time.Time
	subs map[chan []byte]struct{}
}

// Registry is the in-memory set of active and recent delegations.
type Registry struct {
	mu      sync.Mutex
	entries map[string]*entry
	now     func() time.Time
}

func NewRegistry() *Registry { return &Registry{entries: map[string]*entry{}, now: time.Now} }

// Apply feeds a bus event (EventName or OutputEvent) into the registry.
func (r *Registry) Apply(e events.Event) {
	switch e.Name {
	case EventName:
		var n Notice
		if json.Unmarshal(e.Payload, &n) != nil || n.ID == "" {
			return
		}
		switch n.Action {
		case "start":
			r.start(n.Info)
		case "update":
			r.update(n.Info)
		case "end":
			r.end(n.Info)
		}
	case OutputEvent:
		var c Chunk
		if json.Unmarshal(e.Payload, &c) == nil && c.ID != "" {
			r.output(c.ID, []byte(c.Data))
		}
	}
}

func (r *Registry) start(i Info) {
	r.mu.Lock()
	defer r.mu.Unlock()
	if _, ok := r.entries[i.ID]; ok {
		return
	}
	i.Running, i.OK, i.Error, i.Answer, i.Output = true, false, "", "", 0
	if i.Started.IsZero() {
		i.Started = r.now()
	}
	r.entries[i.ID] = &entry{info: i, last: r.now(), subs: map[chan []byte]struct{}{}}
	r.prune()
}

func (r *Registry) output(id string, p []byte) {
	r.mu.Lock()
	defer r.mu.Unlock()
	e := r.entries[id]
	if e == nil || !e.info.Running {
		return
	}
	e.last = r.now()
	e.info.Output += uint64(len(p))
	e.buf = append(e.buf, p...)
	if over := len(e.buf) - BufferMax; over > 0 {
		b := e.buf[over:]
		// Output is JSON lines: drop the cut one.
		if i := bytes.IndexByte(b, '\n'); i >= 0 {
			b = b[i+1:]
		}
		e.buf = append([]byte(nil), b...)
	}
	for ch := range e.subs {
		select {
		case ch <- p:
		default: // slow reader: drop the chunk
		}
	}
}

// update changes a running delegation's agent and waiting state.
func (r *Registry) update(i Info) {
	r.mu.Lock()
	defer r.mu.Unlock()
	e := r.entries[i.ID]
	if e == nil || !e.info.Running {
		return
	}
	e.last = r.now()
	e.info.Backend, e.info.Model, e.info.Effort = i.Backend, i.Model, i.Effort
	e.info.Waiting, e.info.Switches = i.Waiting, i.Switches
}

func (r *Registry) end(i Info) {
	r.mu.Lock()
	defer r.mu.Unlock()
	e := r.entries[i.ID]
	if e == nil {
		return
	}
	if i.Verdict != "" {
		e.info.Verdict = i.Verdict
	}
	e.info.Waiting = ""
	if i.Backend != "" {
		e.info.Backend, e.info.Model, e.info.Effort, e.info.Switches = i.Backend, i.Model, i.Effort, i.Switches
	}
	r.finish(e, i.OK, i.Error, i.Answer, i.Ended)
	r.prune()
}

// finish marks e ended and closes its subscribers. Caller holds mu.
func (r *Registry) finish(e *entry, ok bool, errMsg, answer string, ended time.Time) {
	if !e.info.Running {
		return
	}
	if ended.IsZero() {
		ended = r.now()
	}
	e.info.Running, e.info.OK, e.info.Error, e.info.Answer, e.info.Ended = false, ok, errMsg, answer, ended
	for ch := range e.subs {
		close(ch)
	}
	e.subs = map[chan []byte]struct{}{}
}

// prune keeps only the RecentMax newest finished delegations. Caller holds mu.
func (r *Registry) prune() {
	var done []*entry
	for _, e := range r.entries {
		if !e.info.Running {
			done = append(done, e)
		}
	}
	if len(done) <= RecentMax {
		return
	}
	sort.Slice(done, func(i, j int) bool { return done[i].info.Ended.Before(done[j].info.Ended) })
	for _, e := range done[:len(done)-RecentMax] {
		delete(r.entries, e.info.ID)
	}
}

func (r *Registry) expire() {
	for _, e := range r.entries {
		if e.info.Running && !e.info.Stoppable && r.now().Sub(e.last) > StaleAfter {
			r.finish(e, false, "lost: no report from bc delegate", "", time.Time{})
		}
	}
}

// List returns every tracked delegation, oldest first.
func (r *Registry) List() []Info {
	r.mu.Lock()
	defer r.mu.Unlock()
	r.expire()
	out := make([]Info, 0, len(r.entries))
	for _, e := range r.entries {
		out = append(out, e.info)
	}
	sort.Slice(out, func(i, j int) bool { return out[i].Started.Before(out[j].Started) })
	return out
}

// Attach returns the buffered output and a channel of live chunks that is
// closed when the delegation ends (already closed if it has).
func (r *Registry) Attach(id string) (backlog []byte, out <-chan []byte, cancel func(), ok bool) {
	r.mu.Lock()
	defer r.mu.Unlock()
	e := r.entries[id]
	if e == nil {
		return nil, nil, nil, false
	}
	backlog = append([]byte(nil), e.buf...)
	ch := make(chan []byte, 64)
	if !e.info.Running {
		close(ch)
		return backlog, ch, func() {}, true
	}
	e.subs[ch] = struct{}{}
	return backlog, ch, func() {
		r.mu.Lock()
		defer r.mu.Unlock()
		if _, ok := e.subs[ch]; ok {
			delete(e.subs, ch)
			close(ch)
		}
	}, true
}

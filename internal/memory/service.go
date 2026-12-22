package memory

import (
	"context"
	"crypto/rand"
	"encoding/hex"
	"errors"
	"fmt"
	"log/slog"
	"path/filepath"
	"strings"
	"sync"
	"time"
	"unicode"
	"unicode/utf8"
)

// Runner runs the memory role and returns its answer. The daemon provides
// it (the claude CLI for recall, the agent backend for extraction); tests use
// a fake.
type Runner interface {
	Run(ctx context.Context, job Job) (Answer, error)
}

// Job is one run of the memory role.
type Job struct {
	Dir     string     // the project's directory
	System  string     // system prompt (recall steps)
	Prompt  string     // the brief, or the user message of a recall step
	Source  Provenance // who the run is about (passed to bc memory propose)
	Recall  bool       // an LLM recall step (not an extraction)
	Timeout time.Duration
}

// Answer is what a run returned: its text and, when the runner knows it, the
// cost in US dollars.
type Answer struct {
	Text    string  `json:"-"`
	CostUSD float64 `json:"cost_usd,omitempty"`
}

// SearchOpts tunes one search.
type SearchOpts struct {
	Limit int
	// Explicit is a person's `bc memory search`: the LLM step may take
	// ExplicitTimeout. Otherwise (automatic injection) AutoTimeout applies.
	Explicit bool
	// By is who asked (recorded in the activity feed).
	By Provenance
	// NoLLM turns the LLM step off for this search.
	NoLLM bool
}

// Result is what a search returned and how it was chosen.
type Result struct {
	Hits   []Memory `json:"hits"`
	Method string   `json:"method"` // text, llm, none
	Note   string   `json:"note,omitempty"`
	// Mode says what the LLM read: full, index or candidates (llm only).
	Mode    string  `json:"mode,omitempty"`
	CostUSD float64 `json:"cost_usd,omitempty"`
}

// ApproveResult is the outcome of approving one proposal.
type ApproveResult struct {
	ID     string  `json:"id"`
	Memory *Memory `json:"memory,omitempty"`
	Error  string  `json:"error,omitempty"`
}

// ProposalEdit changes a pending proposal before it is approved.
type ProposalEdit struct {
	Type     *string `json:"type,omitempty"`
	Title    *string `json:"title,omitempty"`
	Content  *string `json:"content,omitempty"`
	TopicKey *string `json:"topic_key,omitempty"`
}

// ExtractJob is a finished run to extract memories from.
type ExtractJob struct {
	Project    Project
	Dir        string
	Source     Provenance
	Transcript string
	// Existing are the titles already known (saved or pending).
	Existing []string
}

const activityMax = 200

// Service is bc's memory: it owns the project's state next to the engine and
// runs the LLM steps. Its methods take the Project resolved by the caller.
type Service struct {
	Home   string
	Policy Policy
	Log    *slog.Logger
	// Runner runs the memory role; nil turns the LLM steps and extraction off.
	Runner Runner
	// LLM and ExtractOn are the config switches.
	LLM       bool
	ExtractOn bool

	mu       sync.Mutex
	store    Store
	cache    map[string]cacheEntry
	spentUSD float64 // US$ the LLM steps reported
	ring     []Event
	pending  map[string]int    // project key -> pending proposals (lazily loaded)
	roots    map[string]string // project key -> root, for events
	rooted   map[string]bool   // projects whose root file is written
	publish  func(Event)
	closing  bool
	ctx      context.Context
	sem      chan struct{}
	wg       sync.WaitGroup
	approve  sync.Mutex
	nowFunc  func() time.Time
}

type cacheEntry struct {
	ids  []int64
	mode string
	exp  time.Time
}

// NewService returns a service with the default policy. Nothing runs until
// SetStore is called with a running engine.
func NewService(home string, log *slog.Logger) *Service {
	if log == nil {
		log = slog.Default()
	}
	pol := DefaultPolicy()
	return &Service{Home: home, Policy: pol, Log: log, cache: map[string]cacheEntry{},
		sem: make(chan struct{}, pol.ExtractConcurrency), nowFunc: time.Now}
}

// OnEvent sets the function that receives every memory event.
func (s *Service) OnEvent(fn func(Event)) {
	s.mu.Lock()
	s.publish = fn
	s.mu.Unlock()
}

// SetStore sets (or with nil, clears) the running engine.
func (s *Service) SetStore(st Store) {
	s.mu.Lock()
	old := s.store
	s.store = st
	s.mu.Unlock()
	if old != nil && old != st {
		_ = old.Close()
	}
}

// Engine returns the running engine or ErrUnavailable.
// EngineWait is Engine, but waits up to wait (or until ctx ends) for the
// engine to come back: a search during an engram restart should not fail.
func (s *Service) EngineWait(ctx context.Context, wait time.Duration) (Store, error) {
	deadline := time.NewTimer(wait)
	defer deadline.Stop()
	tick := time.NewTicker(100 * time.Millisecond)
	defer tick.Stop()
	for {
		st, err := s.Engine()
		if err == nil {
			return st, nil
		}
		select {
		case <-ctx.Done():
			return nil, err
		case <-deadline.C:
			return nil, err
		case <-tick.C:
		}
	}
}

// Spent is the US dollars the memory's LLM steps reported since start.
func (s *Service) Spent() float64 {
	s.mu.Lock()
	defer s.mu.Unlock()
	return s.spentUSD
}

func (s *Service) Engine() (Store, error) {
	s.mu.Lock()
	defer s.mu.Unlock()
	if s.store == nil {
		return nil, ErrUnavailable
	}
	return s.store, nil
}

func (s *Service) addSpent(usd float64) {
	s.mu.Lock()
	s.spentUSD += usd
	s.mu.Unlock()
}

// Notify publishes an engine event (kind engram) with its note.
func (s *Service) Notify(e Event) { s.emit(e) }

// SetContext sets the context extractions run under; Close cancels it.
func (s *Service) SetContext(ctx context.Context) {
	s.mu.Lock()
	s.ctx = ctx
	s.mu.Unlock()
}

// Close stops accepting extractions and waits (up to d) for running ones.
func (s *Service) Close(d time.Duration) {
	s.mu.Lock()
	s.closing = true
	s.mu.Unlock()
	done := make(chan struct{})
	go func() { s.wg.Wait(); close(done) }()
	select {
	case <-done:
	case <-time.After(d):
	}
}

// local is the state of p. It remembers p's root for events; callers hold mu.
func (s *Service) local(p Project) local {
	if s.roots == nil {
		s.roots = map[string]string{}
	}
	s.roots[p.Key] = p.Root
	return local{dir: p.Dir(s.Home)}
}

// emit records an event in the activity feed and publishes it.
func (s *Service) emit(e Event) {
	e.Time = s.nowFunc()
	s.mu.Lock()
	e.Root = s.roots[e.Project]
	s.ring = append(s.ring, e)
	if len(s.ring) > activityMax {
		s.ring = s.ring[len(s.ring)-activityMax:]
	}
	fn := s.publish
	s.mu.Unlock()
	if fn != nil {
		fn(e)
	}
}

// Activity returns the recent events of a project, oldest first.
func (s *Service) Activity(p Project, limit int) []Event {
	s.mu.Lock()
	defer s.mu.Unlock()
	var out []Event
	for _, e := range s.ring {
		if e.Project == p.Key {
			out = append(out, e)
		}
	}
	if limit > 0 && len(out) > limit {
		out = out[len(out)-limit:]
	}
	return out
}

// Save stores a new memory. opID (optional) makes a retry return the same
// memory instead of a duplicate.
func (s *Service) Save(ctx context.Context, p Project, d Draft, opID string) (Memory, error) {
	st, err := s.Engine()
	if err != nil {
		return Memory{}, err
	}
	if err := d.Normalize(); err != nil {
		return Memory{}, err
	}
	d.Title, d.Content = Redact(d.Title), Redact(d.Content)
	d.TopicKey = normalizeTopic(d.TopicKey)
	m, err := st.Save(ctx, p.Key, d, opID)
	if err != nil {
		return Memory{}, err
	}
	m.Pinned = false
	s.touch(ctx, p, st)
	s.emit(eventOf(EventSaved, p, m))
	return m, nil
}

// touch bumps the revision and refreshes the read-only snapshot.
func (s *Service) touch(ctx context.Context, p Project, st Store) {
	s.mu.Lock()
	_, err := s.local(p).bump(func(*meta) {})
	s.noteRoot(p)
	s.mu.Unlock()
	if err != nil {
		s.Log.Warn("memory: sidecar", "project", p.Key, "err", err)
	}
	s.refreshSnapshot(ctx, p, st)
}

// refreshSnapshot writes the snapshot sandboxed readers use (best effort).
func (s *Service) refreshSnapshot(ctx context.Context, p Project, st Store) {
	recent, err := st.Recent(ctx, p.Key, 300)
	if err != nil {
		s.Log.Warn("memory: snapshot", "project", p.Key, "err", err)
		return
	}
	s.mu.Lock()
	pinned, _ := s.local(p).pinnedSet()
	err = s.local(p).writeSnapshot(s.Home, p, withPins(recent, pinned))
	s.mu.Unlock()
	if err != nil {
		s.Log.Warn("memory: snapshot", "project", p.Key, "err", err)
	}
}

func withPins(ms []Memory, pinned map[int64]bool) []Memory {
	for i := range ms {
		ms[i].Pinned = pinned[ms[i].ID]
	}
	return ms
}

// owned returns the memory id of project p, or ErrNotFound.
func (s *Service) owned(ctx context.Context, p Project, id int64) (Store, Memory, error) {
	st, err := s.Engine()
	if err != nil {
		return nil, Memory{}, err
	}
	m, err := st.Get(ctx, p.Key, id, false)
	if err != nil {
		return nil, Memory{}, err
	}
	s.mu.Lock()
	pinned, _ := s.local(p).pinnedSet()
	s.mu.Unlock()
	m.Pinned = pinned[id]
	return st, m, nil
}

// Get returns a memory (with its history when withHistory).
func (s *Service) Get(ctx context.Context, p Project, id int64, withHistory bool) (Memory, error) {
	st, err := s.Engine()
	if err != nil {
		return Memory{}, err
	}
	m, err := st.Get(ctx, p.Key, id, withHistory)
	if err != nil {
		return Memory{}, err
	}
	s.mu.Lock()
	pinned, _ := s.local(p).pinnedSet()
	s.mu.Unlock()
	m.Pinned = pinned[id]
	return m, nil
}

// Update changes a memory.
func (s *Service) Update(ctx context.Context, p Project, id int64, pt Patch) (Memory, error) {
	st, _, err := s.owned(ctx, p, id)
	if err != nil {
		return Memory{}, err
	}
	if pt.Type != nil {
		t := strings.ToLower(strings.TrimSpace(*pt.Type))
		if !validType(t) {
			return Memory{}, fmt.Errorf("type %q: must be one of %s", *pt.Type, strings.Join(Types, ", "))
		}
		pt.Type = &t
	}
	if pt.Title != nil {
		t := Redact(strings.Join(strings.Fields(*pt.Title), " "))
		if t == "" || utf8.RuneCountInString(t) > MaxTitle {
			return Memory{}, fmt.Errorf("title: required, at most %d characters", MaxTitle)
		}
		pt.Title = &t
	}
	if pt.Content != nil {
		c := Redact(strings.TrimSpace(*pt.Content))
		if c == "" || utf8.RuneCountInString(c) > MaxContent {
			return Memory{}, fmt.Errorf("content: required, at most %d characters", MaxContent)
		}
		pt.Content = &c
	}
	if pt.TopicKey != nil {
		k := normalizeTopic(*pt.TopicKey)
		pt.TopicKey = &k
	}
	m, err := st.Update(ctx, p.Key, id, pt)
	if err != nil {
		return Memory{}, err
	}
	s.touch(ctx, p, st)
	s.emit(eventOf(EventUpdated, p, m))
	return m, nil
}

// Delete removes a memory (soft unless hard).
func (s *Service) Delete(ctx context.Context, p Project, id int64, hard bool) error {
	st, m, err := s.owned(ctx, p, id)
	if err != nil {
		return err
	}
	if err := st.Delete(ctx, p.Key, id, hard); err != nil {
		return err
	}
	s.mu.Lock()
	_, _ = s.local(p).bump(func(mt *meta) { mt.Pinned = without(mt.Pinned, id) })
	s.mu.Unlock()
	s.refreshSnapshot(ctx, p, st)
	s.emit(eventOf(EventDeleted, p, m))
	return nil
}

// Pin marks or unmarks a memory. Pinned memories are always injected.
func (s *Service) Pin(ctx context.Context, p Project, id int64, pinned bool) (Memory, error) {
	st, m, err := s.owned(ctx, p, id)
	if err != nil {
		return Memory{}, err
	}
	if err := st.Pin(ctx, p.Key, id, pinned); err != nil {
		return Memory{}, err
	}
	s.mu.Lock()
	_, err = s.local(p).bump(func(mt *meta) {
		mt.Pinned = without(mt.Pinned, id)
		if pinned {
			mt.Pinned = append(mt.Pinned, id)
		}
	})
	s.mu.Unlock()
	if err != nil {
		return Memory{}, err
	}
	m.Pinned = pinned
	s.refreshSnapshot(ctx, p, st)
	s.emit(eventOf(EventPinned, p, m))
	return m, nil
}

func without(ids []int64, id int64) []int64 {
	out := ids[:0]
	for _, v := range ids {
		if v != id {
			out = append(out, v)
		}
	}
	return out
}

// List returns the most recent memories, with their pin state.
func (s *Service) List(ctx context.Context, p Project, limit int) ([]Memory, error) {
	st, err := s.Engine()
	if err != nil {
		return nil, err
	}
	ms, err := st.Recent(ctx, p.Key, limit)
	if err != nil {
		return nil, err
	}
	s.mu.Lock()
	pinned, _ := s.local(p).pinnedSet()
	s.mu.Unlock()
	return withPins(ms, pinned), nil
}

// Search finds memories for query: the text strategy first, then the LLM
// step when the text search is weak. It never fails because of the LLM.
func (s *Service) Search(ctx context.Context, p Project, query string, o SearchOpts) (Result, error) {
	query = strings.TrimSpace(query)
	if query == "" {
		return Result{}, errors.New("query is required")
	}
	if o.Limit <= 0 {
		o.Limit = 5
	}
	st, err := s.EngineWait(ctx, s.Policy.EngineWait)
	if err != nil {
		return Result{}, err
	}
	start := time.Now()
	hits, weak, err := s.textSearch(ctx, st, p, query, o.Limit)
	if err != nil {
		return Result{}, err
	}
	res := Result{Method: "text", Hits: hits}
	if len(hits) == 0 {
		res.Method = "none"
	}
	// The memory role never recalls: an LLM step must not start another one.
	if weak && !o.NoLLM && s.LLM && s.Runner != nil && o.By.Role != "memory" {
		timeout := s.Policy.AutoTimeout
		if o.Explicit {
			timeout = s.Policy.ExplicitTimeout
		}
		lctx, cancel := context.WithTimeout(ctx, timeout)
		out, err := s.llmPick(lctx, st, p, query, o.Limit)
		cancel()
		res.CostUSD = out.cost
		s.addSpent(out.cost)
		switch {
		case errors.Is(err, errNoEntries):
			// nothing to recall from
		case err != nil:
			res.Note = "llm: " + err.Error() // the text hits stay
		case out.empty:
			// The model said nothing is relevant: say so, never fill with weak text hits.
			res.Hits, res.Method, res.Mode, res.Note = nil, "none", out.mode, "llm: ninguna memoria relevante"
		default:
			res.Hits, res.Method, res.Mode = out.hits, "llm", out.mode
		}
	}
	s.emit(Event{Kind: EventRecalled, Project: p.Key, Query: Redact(query), Count: len(res.Hits), Method: res.Method,
		Author: o.By.Author, Stage: o.By.Stage, Role: o.By.Role, Plan: o.By.Plan, Note: res.Note,
		CostUSD: res.CostUSD, Millis: time.Since(start).Milliseconds()})
	return res, nil
}

// textSearch is strategy S1: match_mode=all on the raw query; when that gives
// fewer than FillBelow hits, the rest is filled with match_mode=any on the
// query without stopwords. weak reports fewer than WeakBelow strict hits.
func (s *Service) textSearch(ctx context.Context, st Store, p Project, query string, limit int) ([]Memory, bool, error) {
	all, err := st.Search(ctx, p.Key, query, MatchAll, limit)
	if err != nil {
		return nil, false, err
	}
	weak := len(all) < s.Policy.WeakBelow
	out := hitsMemories(all)
	if len(out) < s.Policy.FillBelow {
		if kw := keywords(query); kw != "" {
			anyHits, err := st.Search(ctx, p.Key, kw, MatchAny, limit)
			if err != nil {
				return nil, false, err
			}
			seen := map[int64]bool{}
			for _, m := range out {
				seen[m.ID] = true
			}
			for _, h := range anyHits {
				if !seen[h.ID] && len(out) < limit {
					seen[h.ID] = true
					out = append(out, h.Memory)
				}
			}
		}
	}
	s.mu.Lock()
	pinned, _ := s.local(p).pinnedSet()
	s.mu.Unlock()
	return withPins(out, pinned), weak, nil
}

func hitsMemories(hs []Hit) []Memory {
	out := make([]Memory, 0, len(hs))
	for _, h := range hs {
		out = append(out, h.Memory)
	}
	return out
}

// keywords drops punctuation and stopwords from a query.
func keywords(q string) string {
	var out []string
	for _, w := range strings.FieldsFunc(strings.ToLower(q), func(r rune) bool { return !unicode.IsLetter(r) && !unicode.IsDigit(r) }) {
		if !stopwords[w] {
			out = append(out, w)
		}
	}
	return strings.Join(out, " ")
}

func eventOf(kind string, p Project, m Memory) Event {
	return Event{Kind: kind, Project: p.Key, ID: m.ID, Type: m.Type, Title: m.Title,
		Author: m.Author, Stage: m.Stage, Role: m.Role, Plan: m.Plan}
}

// normalizeTopic makes a stable topic key: lowercase, [a-z0-9/_.-], with
// other runs replaced by "-".
func normalizeTopic(k string) string {
	var b strings.Builder
	dash := false
	for _, r := range strings.ToLower(strings.TrimSpace(k)) {
		ok := r >= 'a' && r <= 'z' || r >= '0' && r <= '9' || r == '/' || r == '_' || r == '.'
		if ok {
			b.WriteRune(r)
			dash = false
		} else if !dash && b.Len() > 0 {
			b.WriteByte('-')
			dash = true
		}
	}
	out := strings.Trim(b.String(), "-")
	if len(out) > 120 {
		out = out[:120]
	}
	return out
}

// newID is a short random id for proposals.
func newID() string {
	var b [6]byte
	_, _ = rand.Read(b[:])
	return "p" + hex.EncodeToString(b[:])
}

// noteRoot writes the project's root next to its memory, so the dashboard can
// list projects that have memories or proposals but no running session (called
// with mu held; once per project per process).
func (s *Service) noteRoot(p Project) {
	if p.Root == "" {
		return
	}
	if s.rooted == nil {
		s.rooted = map[string]bool{}
	}
	if s.rooted[p.Key] {
		return
	}
	s.rooted[p.Key] = true
	if err := writeAtomic(filepath.Join(p.Dir(s.Home), "root"), []byte(p.Root+"\n")); err != nil {
		s.Log.Warn("memory: root file", "project", p.Key, "err", err)
	}
}

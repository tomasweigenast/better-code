// Package live keeps what each bc session is doing right now: its state,
// current tool, pending permission, context use, cost, model and todo
// progress. It is pure (an injectable clock, no I/O except the transcript
// tailer) and fed by the daemon from hook events, `bc statusline` reports,
// the session transcript and PTY output counters. Any other source (e.g.
// OpenTelemetry) can feed it through the same setters.
package live

import (
	"encoding/json"
	"fmt"
	"regexp"
	"sort"
	"strings"
	"sync"
	"time"
)

// State is a session's live state.
type State string

const (
	Working      State = "working"
	Permission   State = "permission"
	WaitingInput State = "waiting_input"
	Idle         State = "idle"
	Compacting   State = "compacting"
	Stuck        State = "stuck"
)

// PendingPermission is a permission dialog Claude is showing.
type PendingPermission struct {
	Tool    string    `json:"tool"`
	Summary string    `json:"summary,omitempty"`
	Since   time.Time `json:"since"`
	// Suggestions: the dialog offers "yes, don't ask again" (2nd option).
	Suggestions bool `json:"suggestions,omitempty"`
}

// Todos is the progress of the session's TodoWrite list.
type Todos struct {
	Done    int    `json:"done"`
	Total   int    `json:"total"`
	Current string `json:"current,omitempty"`
}

// Diff is a `git diff --stat` summary.
type Diff struct {
	Files   int    `json:"files"`
	Added   int    `json:"added"`
	Removed int    `json:"removed"`
	Stat    string `json:"stat,omitempty"`
}

// ToolDecision is the last permission decision Claude reported (telemetry).
type ToolDecision struct {
	Tool     string    `json:"tool"`
	Decision string    `json:"decision"` // accept | reject
	Source   string    `json:"source"`   // config, user_temporary, user_permanent, user_reject...
	At       time.Time `json:"at"`
}

// Session is the live view of one session.
type Session struct {
	State         State              `json:"state"`
	Activity      string             `json:"activity,omitempty"` // "Bash: go test ./..."
	ActivitySince time.Time          `json:"activity_since,omitzero"`
	Permission    *PendingPermission `json:"permission,omitempty"`
	Context       float64            `json:"context,omitempty"` // % of the context window used
	Cost          float64            `json:"cost,omitempty"`    // USD
	Model         string             `json:"model,omitempty"`
	InputTokens   int64              `json:"input_tokens,omitempty"`
	OutputTokens  int64              `json:"output_tokens,omitempty"`
	Todos         *Todos             `json:"todos,omitempty"`
	Diff          *Diff              `json:"diff,omitempty"`
	LastEventAt   time.Time          `json:"last_event_at,omitzero"`
	Error         string             `json:"error,omitempty"` // last API error / rate limit notice
	Decision      *ToolDecision      `json:"decision,omitempty"`
	Transcript    string             `json:"-"`
	Dir           string             `json:"-"`
}

// Alert is something worth telling the user about (Telegram, feed).
type Alert struct {
	Session string `json:"session"`
	Kind    string `json:"kind"` // context | stuck | plan_summary | agent_stalled
	Text    string `json:"text"`
	// Delegation is the stalled agent (kind agent_stalled).
	Delegation string `json:"delegation,omitempty"`
}

// AlertEvent is the bus event name of an Alert.
const AlertEvent = "bc.alert"

// ContextWarn is the context % past which the user is warned once.
const ContextWarn = 85

type entry struct {
	Session
	activityAt time.Time // last hook event or PTY output
	output     uint64
	warnedCtx  bool
	otelCost   bool // cost comes from telemetry: the status line no longer overrides it
	otelTokens bool
	stuckSent  bool
	permAt     time.Time // when the last PermissionRequest arrived
	offset     int64     // transcript bytes consumed
	partial    []byte
}

// Tracker holds every session's live state.
type Tracker struct {
	mu  sync.Mutex
	now func() time.Time
	s   map[string]*entry
}

// New returns a tracker using now as its clock (time.Now if nil).
func New(now func() time.Time) *Tracker {
	if now == nil {
		now = time.Now
	}
	return &Tracker{now: now, s: map[string]*entry{}}
}

func (t *Tracker) get(id string) *entry {
	e, ok := t.s[id]
	if !ok {
		e = &entry{Session: Session{State: Idle}}
		t.s[id] = e
	}
	return e
}

// Get returns a copy of a session's live state.
func (t *Tracker) Get(id string) (Session, bool) {
	t.mu.Lock()
	defer t.mu.Unlock()
	e, ok := t.s[id]
	if !ok {
		return Session{}, false
	}
	return e.copy(), true
}

func (e *entry) copy() Session {
	s := e.Session
	if s.Permission != nil {
		p := *s.Permission
		s.Permission = &p
	}
	if s.Todos != nil {
		td := *s.Todos
		s.Todos = &td
	}
	if s.Diff != nil {
		d := *s.Diff
		s.Diff = &d
	}
	return s
}

// All returns a copy of every session's live state.
func (t *Tracker) All() map[string]Session {
	t.mu.Lock()
	defer t.mu.Unlock()
	m := make(map[string]Session, len(t.s))
	for id, e := range t.s {
		m[id] = e.copy()
	}
	return m
}

// Remove forgets a session.
func (t *Tracker) Remove(id string) {
	t.mu.Lock()
	delete(t.s, id)
	t.mu.Unlock()
}

type hookPayload struct {
	ToolName         string          `json:"tool_name"`
	ToolInput        json.RawMessage `json:"tool_input"`
	Message          string          `json:"message"`
	NotificationType string          `json:"notification_type"`
	TranscriptPath   string          `json:"transcript_path"`
	Cwd              string          `json:"cwd"`
	Suggestions      json.RawMessage `json:"permission_suggestions"`
}

// apiError matches Notification texts about API failures and rate limits.
var apiError = regexp.MustCompile(`(?i)rate.?limit|usage limit|overloaded|api error|too many requests|quota`)

// HookResult is what a hook event told about the session, for the daemon to
// annotate the published event with.
type HookResult struct {
	// Duplicate: a permission Notification for a dialog a PermissionRequest
	// already reported.
	Duplicate bool
	// WaitingInput: Claude has been waiting for the user (idle_prompt).
	WaitingInput bool
	// APIError: the Notification is about an API error or rate limit.
	APIError bool
}

// Hook applies a hook event.
func (t *Tracker) Hook(id, event string, payload []byte) (r HookResult) {
	var p hookPayload
	_ = json.Unmarshal(payload, &p)
	t.mu.Lock()
	defer t.mu.Unlock()
	e := t.get(id)
	now := t.now()
	e.LastEventAt, e.activityAt, e.stuckSent = now, now, false
	if p.TranscriptPath != "" {
		e.Transcript = p.TranscriptPath
	}
	if p.Cwd != "" {
		e.Dir = p.Cwd
	}
	switch event {
	case "SessionStart":
		e.State, e.Activity, e.Permission = Idle, "", nil
	case "UserPromptSubmit":
		e.State, e.Permission, e.Error = Working, nil, ""
		e.Activity, e.ActivitySince = "Thinking", now
	case "PreToolUse":
		e.State, e.Permission = Working, nil
		e.Activity, e.ActivitySince = Activity(p.ToolName, p.ToolInput), now
	case "PostToolUse":
		e.State, e.Permission = Working, nil
		e.Activity, e.ActivitySince = "Thinking", now
	case "PermissionRequest":
		e.State = Permission
		e.permAt = now
		e.Permission = &PendingPermission{Tool: p.ToolName, Summary: Summary(p.ToolName, p.ToolInput), Since: now,
			Suggestions: hasSuggestions(p.Suggestions)}
	case "Notification":
		switch {
		case p.NotificationType == "idle_prompt":
			e.State, e.Activity = WaitingInput, ""
			r.WaitingInput = true
		case p.NotificationType == "permission_prompt" || strings.Contains(strings.ToLower(p.Message), "permission"):
			r.Duplicate = e.Permission != nil && now.Sub(e.permAt) < 30*time.Second
			if e.Permission == nil {
				e.State = Permission
			}
		}
		if apiError.MatchString(p.Message) {
			e.Error = p.Message
			r.APIError = true
		}
	case "PreCompact":
		e.State, e.Activity, e.ActivitySince = Compacting, "Compacting context", now
	case "Stop":
		e.State, e.Activity, e.Permission = Idle, "", nil
	case "SessionEnd":
		e.State, e.Activity, e.Permission = Idle, "", nil
	}
	return r
}

func hasSuggestions(raw json.RawMessage) bool {
	s := strings.TrimSpace(string(raw))
	return s != "" && s != "null" && s != "[]" && s != "{}"
}

// KeySent records keys bc sent to the session: Enter or Esc answer a
// pending permission dialog.
func (t *Tracker) KeySent(id string, b []byte) {
	if len(b) == 0 || (b[0] != '\r' && b[0] != 0x1b && !(len(b) == 1 && b[0] >= '1' && b[0] <= '9')) {
		return
	}
	t.mu.Lock()
	defer t.mu.Unlock()
	e, ok := t.s[id]
	if !ok || e.Permission == nil {
		return
	}
	e.Permission = nil
	if b[0] == 0x1b {
		e.State = Idle
	} else {
		e.State = Working
	}
}

// StatusLine applies a Claude Code statusLine JSON payload. It returns a
// context alert the first time the session passes ContextWarn %.
func (t *Tracker) StatusLine(id string, payload []byte) []Alert {
	var p struct {
		Model struct {
			ID          string `json:"id"`
			DisplayName string `json:"display_name"`
		} `json:"model"`
		Cost struct {
			TotalCostUSD float64 `json:"total_cost_usd"`
		} `json:"cost"`
		TranscriptPath string `json:"transcript_path"`
		Context        *struct {
			Size           float64  `json:"context_window_size"`
			UsedPercentage *float64 `json:"used_percentage"`
			TotalInput     int64    `json:"total_input_tokens"`
			TotalOutput    int64    `json:"total_output_tokens"`
			Current        *struct {
				Input       float64 `json:"input_tokens"`
				CacheCreate float64 `json:"cache_creation_input_tokens"`
				CacheRead   float64 `json:"cache_read_input_tokens"`
			} `json:"current_usage"`
		} `json:"context_window"`
	}
	if json.Unmarshal(payload, &p) != nil {
		return nil
	}
	t.mu.Lock()
	defer t.mu.Unlock()
	e := t.get(id)
	if p.Model.DisplayName != "" {
		e.Model = p.Model.DisplayName
	} else if p.Model.ID != "" {
		e.Model = p.Model.ID
	}
	if p.Cost.TotalCostUSD > 0 && !e.otelCost {
		e.Cost = p.Cost.TotalCostUSD
	}
	if p.TranscriptPath != "" {
		e.Transcript = p.TranscriptPath
	}
	if c := p.Context; c != nil {
		switch {
		case c.UsedPercentage != nil:
			e.Context = *c.UsedPercentage
		case c.Current != nil && c.Size > 0:
			e.Context = 100 * (c.Current.Input + c.Current.CacheCreate + c.Current.CacheRead) / c.Size
		}
		if (c.TotalInput > 0 || c.TotalOutput > 0) && !e.otelTokens {
			e.InputTokens, e.OutputTokens = c.TotalInput, c.TotalOutput
		}
	}
	return t.contextAlert(id, e)
}

func (t *Tracker) contextAlert(id string, e *entry) []Alert {
	if e.Context < ContextWarn {
		if e.Context < ContextWarn-10 {
			e.warnedCtx = false // compacted or cleared: warn again next time
		}
		return nil
	}
	if e.warnedCtx {
		return nil
	}
	e.warnedCtx = true
	return []Alert{{Session: id, Kind: "context", Text: fmt.Sprintf("context %.0f%% full", e.Context)}}
}

// SetCost sets a session's cost (e.g. from telemetry, authoritative).
func (t *Tracker) SetCost(id string, usd float64) {
	t.mu.Lock()
	t.get(id).Cost = usd
	t.mu.Unlock()
}

// AddCost applies telemetry cost: an increment, or the running total when
// cumulative. From then on it is the authoritative cost.
func (t *Tracker) AddCost(id string, usd float64, cumulative bool) {
	t.mu.Lock()
	e := t.get(id)
	if cumulative {
		e.Cost = usd
	} else {
		e.Cost += usd
	}
	e.otelCost = true
	t.mu.Unlock()
}

// AddTokens is AddCost for input/output tokens.
func (t *Tracker) AddTokens(id string, in, out int64, cumulative bool) {
	t.mu.Lock()
	e := t.get(id)
	if cumulative {
		if in > 0 {
			e.InputTokens = in
		}
		if out > 0 {
			e.OutputTokens = out
		}
	} else {
		e.InputTokens += in
		e.OutputTokens += out
	}
	e.otelTokens = true
	t.mu.Unlock()
}

// SetDecision records the last tool permission decision.
func (t *Tracker) SetDecision(id string, d ToolDecision) {
	t.mu.Lock()
	if d.At.IsZero() {
		d.At = t.now()
	}
	t.get(id).Decision = &d
	t.mu.Unlock()
}

// APIError records an API error and reports whether it is new (the session
// had none since its last prompt), i.e. worth telling the user about.
func (t *Tracker) APIError(id, msg string) bool {
	t.mu.Lock()
	defer t.mu.Unlock()
	e := t.get(id)
	fresh := e.Error == ""
	e.Error = msg
	return fresh
}

// SetDiff records a session's diff summary.
func (t *Tracker) SetDiff(id string, d *Diff) {
	t.mu.Lock()
	t.get(id).Diff = d
	t.mu.Unlock()
}

// Check marks working sessions with no hook events and no PTY output
// (outputs: byte counters of the running sessions) for longer than after as stuck,
// returning one alert per newly stuck session. after <= 0 disables it.
func (t *Tracker) Check(outputs map[string]uint64, after time.Duration) []Alert {
	t.mu.Lock()
	defer t.mu.Unlock()
	now := t.now()
	var alerts []Alert
	ids := make([]string, 0, len(t.s))
	for id := range t.s {
		ids = append(ids, id)
	}
	sort.Strings(ids)
	for _, id := range ids {
		e := t.s[id]
		n, ok := outputs[id]
		if !ok {
			continue // not running
		}
		if n != e.output {
			e.output = n
			e.activityAt = now
			if e.State == Stuck {
				e.State, e.stuckSent = Working, false
			}
		}
		if after <= 0 || e.State != Working || e.stuckSent || now.Sub(e.activityAt) < after {
			continue
		}
		e.State, e.stuckSent = Stuck, true
		what := e.Activity
		if what == "" {
			what = "working"
		}
		alerts = append(alerts, Alert{Session: id, Kind: "stuck",
			Text: fmt.Sprintf("no activity for %s (%s)", now.Sub(e.activityAt).Round(time.Second), what)})
	}
	return alerts
}

// Activity describes a tool call in a few words.
func Activity(tool string, input json.RawMessage) string {
	if tool == "" {
		return "Working"
	}
	s := Summary(tool, input)
	if s == "" {
		return tool
	}
	return tool + ": " + clip(firstLine(s), 120)
}

// Summary is the most telling part of a tool's input: the Bash command, the
// file path, the URL, or the input JSON truncated.
func Summary(tool string, input json.RawMessage) string {
	var m map[string]any
	if json.Unmarshal(input, &m) != nil || len(m) == 0 {
		return ""
	}
	for _, k := range []string{"command", "file_path", "notebook_path", "url", "pattern", "path", "query", "description", "prompt"} {
		if v, ok := m[k].(string); ok && v != "" {
			return clip(v, 500)
		}
	}
	b, _ := json.Marshal(m)
	return clip(string(b), 300)
}

func firstLine(s string) string {
	if i := strings.IndexByte(s, '\n'); i >= 0 {
		return s[:i] + " …"
	}
	return s
}

func clip(s string, n int) string {
	r := []rune(strings.TrimSpace(s))
	if len(r) <= n {
		return string(r)
	}
	return string(r[:n-1]) + "…"
}

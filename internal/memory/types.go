// Package memory is bc's per-project memory: decisions, conventions,
// gotchas and facts that agents save and later agents recall. The storage
// engine is engram (a supervised process behind the Store interface); bc owns
// the project identity, validation, redaction, proposals, the LLM recall step
// and what agents see.
package memory

import (
	"encoding/json"
	"fmt"
	"strings"
	"time"
	"unicode/utf8"
)

// Types of memory. Anything else is rejected.
const (
	TypeDecision   = "decision"
	TypeConvention = "convention"
	TypeGotcha     = "gotcha"
	TypeFact       = "fact"
)

// Types lists the valid memory types.
var Types = []string{TypeDecision, TypeConvention, TypeGotcha, TypeFact}

// Limits. engram silently truncates content over 50,000 characters, so bc
// refuses instead of losing text.
const (
	MaxTitle   = 200
	MaxContent = 8000
)

// Provenance says who saved a memory. It is stored in engram's tool_name
// field (the only free metadata slot) as JSON with a "bc1:" prefix.
type Provenance struct {
	Author string `json:"author,omitempty"` // backend/model, e.g. claude/sonnet
	Stage  string `json:"stage,omitempty"`
	Role   string `json:"role,omitempty"`
	Plan   string `json:"plan,omitempty"`
	Source string `json:"src,omitempty"` // cli, propose, approve, extract
}

const provPrefix = "bc1:"

// encode is the tool_name value of p.
func (p Provenance) encode() string {
	b, _ := json.Marshal(p)
	return provPrefix + string(b)
}

// decodeProvenance reads tool_name; anything not written by bc is empty.
func decodeProvenance(tool string) Provenance {
	var p Provenance
	if rest, ok := strings.CutPrefix(tool, provPrefix); ok {
		_ = json.Unmarshal([]byte(rest), &p)
	}
	return p
}

// Memory is one saved memory as bc shows it.
type Memory struct {
	ID        int64      `json:"id"`
	Project   string     `json:"project"`
	Type      string     `json:"type"`
	Title     string     `json:"title"`
	Content   string     `json:"content,omitempty"`
	TopicKey  string     `json:"topic_key,omitempty"`
	Pinned    bool       `json:"pinned"`
	Revision  int        `json:"revision"`
	Author    string     `json:"author,omitempty"`
	Stage     string     `json:"stage,omitempty"`
	Role      string     `json:"role,omitempty"`
	Plan      string     `json:"plan,omitempty"`
	Source    string     `json:"source,omitempty"`
	CreatedAt time.Time  `json:"created_at"`
	UpdatedAt time.Time  `json:"updated_at"`
	Score     float64    `json:"score,omitempty"`
	History   []Revision `json:"history,omitempty"`
}

// Revision is one earlier version of a memory (from engram's history).
type Revision struct {
	Title     string    `json:"title"`
	Content   string    `json:"content"`
	Type      string    `json:"type"`
	UpdatedAt time.Time `json:"updated_at"`
}

// Draft is what a caller saves: validated and redacted by Validate and
// Redact before it reaches the store.
type Draft struct {
	Type     string     `json:"type"`
	Title    string     `json:"title"`
	Content  string     `json:"content"`
	TopicKey string     `json:"topic_key,omitempty"`
	Prov     Provenance `json:"prov"`
}

// Normalize trims the draft and validates it. It does not redact.
func (d *Draft) Normalize() error {
	d.Type = strings.ToLower(strings.TrimSpace(d.Type))
	if d.Type == "" {
		d.Type = TypeFact
	}
	if !validType(d.Type) {
		return fmt.Errorf("type %q: must be one of %s", d.Type, strings.Join(Types, ", "))
	}
	d.Title = strings.Join(strings.Fields(d.Title), " ")
	d.Content = strings.TrimSpace(d.Content)
	d.TopicKey = strings.TrimSpace(d.TopicKey)
	if d.Title == "" {
		return fmt.Errorf("title is required")
	}
	if utf8.RuneCountInString(d.Title) > MaxTitle {
		return fmt.Errorf("title: more than %d characters", MaxTitle)
	}
	if d.Content == "" {
		return fmt.Errorf("content is required")
	}
	if n := utf8.RuneCountInString(d.Content); n > MaxContent {
		return fmt.Errorf("content: %d characters, the limit is %d; make it shorter or split it", n, MaxContent)
	}
	if len(d.TopicKey) > 120 {
		return fmt.Errorf("topic_key: more than 120 characters")
	}
	return nil
}

func validType(t string) bool {
	for _, v := range Types {
		if v == t {
			return true
		}
	}
	return false
}

// Patch changes some fields of a memory; nil fields stay.
type Patch struct {
	Type     *string `json:"type,omitempty"`
	Title    *string `json:"title,omitempty"`
	Content  *string `json:"content,omitempty"`
	TopicKey *string `json:"topic_key,omitempty"`
}

// Proposal is a memory an extractor (or an agent) suggests; it is saved only
// after someone approves it.
type Proposal struct {
	ID        string     `json:"id"`
	Project   string     `json:"project"`
	Status    string     `json:"status"` // pending, approved, rejected
	Type      string     `json:"type"`
	Title     string     `json:"title"`
	Content   string     `json:"content"`
	TopicKey  string     `json:"topic_key,omitempty"`
	Source    Provenance `json:"source"`
	Memory    int64      `json:"memory,omitempty"` // engram id once approved
	Reason    string     `json:"reason,omitempty"` // why it was rejected or skipped
	CreatedAt time.Time  `json:"created_at"`
	UpdatedAt time.Time  `json:"updated_at"`
}

// Proposal statuses.
const (
	StatusPending  = "pending"
	StatusApproved = "approved"
	StatusRejected = "rejected"
)

// Event kinds published as bc.memory.
const (
	EventSaved    = "saved"
	EventUpdated  = "updated"
	EventPinned   = "pinned"
	EventDeleted  = "deleted"
	EventRecalled = "recalled"
	EventProposed = "proposed"
	EventApproved = "approved"
	EventRejected = "rejected"
	EventEngram   = "engram"
	EventExtract  = "extracting"
)

// Event is the payload of bc.memory: enough for a live feed.
type Event struct {
	Kind     string    `json:"kind"`
	Project  string    `json:"project"`
	Root     string    `json:"root,omitempty"` // the project's directory (matches the snapshot's project root)
	Time     time.Time `json:"time"`
	ID       int64     `json:"id,omitempty"`
	Proposal string    `json:"proposal,omitempty"`
	Type     string    `json:"type,omitempty"`
	Title    string    `json:"title,omitempty"`
	Author   string    `json:"author,omitempty"`
	Stage    string    `json:"stage,omitempty"`
	Role     string    `json:"role,omitempty"`
	Plan     string    `json:"plan,omitempty"`
	Query    string    `json:"query,omitempty"`
	Count    int       `json:"count,omitempty"`
	Method   string    `json:"method,omitempty"` // recall: text, llm or none
	Note     string    `json:"note,omitempty"`
	CostUSD  float64   `json:"cost_usd,omitempty"`
	Millis   int64     `json:"millis,omitempty"`
}

// Package notes is the log of short messages agents send each other through
// bc (`bc note`, `bc result`): findings, results and hand-offs between plan
// stages and their check agents. Notes persist per scope (a plan, or a
// project dir) as JSON lines.
package notes

import (
	"bufio"
	"crypto/sha256"
	"encoding/hex"
	"encoding/json"
	"fmt"
	"os"
	"path/filepath"
	"strconv"
	"strings"
	"sync"
	"time"
)

// Kinds of notes.
const (
	KindInfo    = "info"
	KindRisk    = "risk"
	KindNit     = "nit"
	KindHandoff = "handoff"
	KindResult  = "result" // Title is the verdict line, Verdict ok|fail
)

// Verdicts of a result note.
const (
	VerdictOK   = "ok"
	VerdictFail = "fail"
)

// Note is one message.
type Note struct {
	ID      string    `json:"id"`
	Scope   string    `json:"scope"`
	Plan    string    `json:"plan,omitempty"`
	Stage   string    `json:"stage,omitempty"` // sender's stage
	Role    string    `json:"role,omitempty"`  // sender's delegate role ("" = the stage agent)
	Agent   string    `json:"agent,omitempty"` // sender's backend/model
	Session string    `json:"session,omitempty"`
	Dir     string    `json:"dir,omitempty"`
	To      string    `json:"to,omitempty"` // stage id, "*" or "" = everyone
	Kind    string    `json:"kind"`
	Verdict string    `json:"verdict,omitempty"`
	Title   string    `json:"title"`
	Body    string    `json:"body,omitempty"`
	Time    time.Time `json:"time"`
}

// Validate checks a note before it is added.
func (n Note) Validate() error {
	switch n.Kind {
	case KindInfo, KindRisk, KindNit, KindHandoff:
	case KindResult:
		if n.Verdict != VerdictOK && n.Verdict != VerdictFail {
			return fmt.Errorf("result verdict must be ok or fail")
		}
	default:
		return fmt.Errorf("unknown note kind %q (info, risk, nit, handoff, result)", n.Kind)
	}
	if strings.TrimSpace(n.Title) == "" {
		return fmt.Errorf("a note needs a title")
	}
	if len(n.Title) > 300 {
		return fmt.Errorf("title too long (%d chars, max 300): put the detail in the body", len(n.Title))
	}
	return nil
}

// For reports whether the note is addressed to stage.
func (n Note) For(stage string) bool { return n.To == "" || n.To == "*" || n.To == stage }

// Line is the note in one line: "id [kind → to] stage · role (agent): title".
// The stage agent shows as "implementador"; a note from outside any stage
// (the plan's main session) as "plan".
func (n Note) Line() string {
	var from string
	switch {
	case n.Stage != "" && n.Role != "":
		from = n.Stage + " · " + n.Role
	case n.Stage != "":
		from = n.Stage + " · implementador"
	case n.Role != "":
		from = n.Role
	case n.Plan != "" || strings.HasPrefix(n.Scope, "plan-"):
		from = "plan"
	default:
		from = "sesión"
	}
	if n.Agent != "" {
		from += " (" + n.Agent + ")"
	}
	k := n.Kind
	if n.Verdict != "" {
		k += " " + n.Verdict
	}
	if n.To != "" && n.To != "*" {
		k += " → " + n.To
	}
	return fmt.Sprintf("%s [%s] %s: %s", n.ID, k, from, n.Title)
}

// Lines renders notes one per line (bc note ls).
func Lines(ns []Note) string {
	var b strings.Builder
	for _, n := range ns {
		b.WriteString(n.Line() + "\n")
	}
	return strings.TrimRight(b.String(), "\n")
}

// Full is the note's line and its body (bc note get).
func (n Note) Full() string {
	if n.Body == "" {
		return n.Line()
	}
	return n.Line() + "\n\n" + n.Body
}

// ScopeFor is the scope of a plan, or else of a project dir.
func ScopeFor(plan, dir string) string {
	if plan != "" {
		return "plan-" + plan
	}
	h := sha256.Sum256([]byte(filepath.Clean(dir)))
	return "dir-" + hex.EncodeToString(h[:6])
}

// Store keeps notes in memory and in Dir/<scope>.jsonl.
type Store struct {
	Dir string

	mu     sync.Mutex
	loaded map[string][]Note
}

func (s *Store) load(scope string) []Note {
	if s.loaded == nil {
		s.loaded = map[string][]Note{}
	}
	if ns, ok := s.loaded[scope]; ok {
		return ns
	}
	var ns []Note
	if f, err := os.Open(s.path(scope)); err == nil {
		sc := bufio.NewScanner(f)
		sc.Buffer(make([]byte, 64<<10), 4<<20)
		for sc.Scan() {
			var n Note
			if json.Unmarshal(sc.Bytes(), &n) == nil {
				ns = append(ns, n)
			}
		}
		f.Close()
	}
	s.loaded[scope] = ns
	return ns
}

func (s *Store) path(scope string) string { return filepath.Join(s.Dir, scope+".jsonl") }

// Add stores n (its Scope must be set) and returns it with ID and Time.
func (s *Store) Add(n Note) (Note, error) {
	if err := n.Validate(); err != nil {
		return n, err
	}
	s.mu.Lock()
	defer s.mu.Unlock()
	ns := s.load(n.Scope)
	n.ID = "n" + strconv.Itoa(len(ns)+1)
	if n.Time.IsZero() {
		n.Time = time.Now()
	}
	b, _ := json.Marshal(n)
	if err := os.MkdirAll(s.Dir, 0o700); err != nil {
		return n, err
	}
	f, err := os.OpenFile(s.path(n.Scope), os.O_CREATE|os.O_APPEND|os.O_WRONLY, 0o600)
	if err != nil {
		return n, err
	}
	defer f.Close()
	if _, err := f.Write(append(b, '\n')); err != nil {
		return n, err
	}
	s.loaded[n.Scope] = append(ns, n)
	return n, nil
}

// Filter selects notes in List.
type Filter struct {
	For   string    // addressed to this stage
	From  string    // sent by this stage
	Role  string    // sent by this role
	Kind  string    // of this kind
	Dir   string    // sent from inside this dir
	Since time.Time // at or after this time
}

func (f Filter) match(n Note) bool {
	switch {
	case f.For != "" && !n.For(f.For):
	case f.From != "" && n.Stage != f.From:
	case f.Role != "" && n.Role != f.Role:
	case f.Kind != "" && n.Kind != f.Kind:
	case f.Dir != "" && n.Dir != f.Dir && !strings.HasPrefix(n.Dir, f.Dir+string(filepath.Separator)):
	case !f.Since.IsZero() && n.Time.Before(f.Since):
	default:
		return true
	}
	return false
}

// List returns the scope's notes matching f, oldest first.
func (s *Store) List(scope string, f Filter) []Note {
	s.mu.Lock()
	defer s.mu.Unlock()
	var out []Note
	for _, n := range s.load(scope) {
		if f.match(n) {
			out = append(out, n)
		}
	}
	return out
}

// Get returns the note id of scope.
func (s *Store) Get(scope, id string) (Note, bool) {
	s.mu.Lock()
	defer s.mu.Unlock()
	for _, n := range s.load(scope) {
		if n.ID == id {
			return n, true
		}
	}
	return Note{}, false
}

// Findings renders the notes a check agent sent as the RISK/NIT/INFO lines
// and the RESULTADO line the workflow machine reads.
func Findings(ns []Note) string {
	var b strings.Builder
	verdict := ""
	for _, n := range ns {
		switch n.Kind {
		case KindRisk, KindNit, KindInfo:
			fmt.Fprintf(&b, "%s %s", strings.ToUpper(n.Kind), n.Title)
			if n.Body != "" {
				fmt.Fprintf(&b, " (detalle: bc note get %s)", n.ID)
			}
			b.WriteByte('\n')
		case KindResult:
			verdict = n.Verdict
		}
	}
	switch verdict {
	case VerdictOK:
		b.WriteString("RESULTADO: OK\n")
	case VerdictFail:
		b.WriteString("RESULTADO: FALLA\n")
	}
	return b.String()
}

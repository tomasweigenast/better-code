// Package tlog is the structured log of a headless agent run: what bc
// sent the agent, what the agent said, the tools it ran and their output, and
// bc's own notes. Entries travel as JSON lines (one entry per line), so the
// dashboard can tell them apart; writers that are not a Sink get readable text.
package tlog

import (
	"encoding/json"
	"io"
	"strings"
	"sync"
	"time"
)

// Entry kinds.
const (
	KindBC     = "bc"     // a note from bc (commit, conflict, failure)
	KindPhase  = "phase"  // a phase header (implementing, a check step)
	KindSent   = "sent"   // a brief or prompt sent to the agent
	KindAgent  = "agent"  // text written by the agent
	KindTool   = "tool"   // a tool call
	KindResult = "result" // the output of a tool call (by ID)
	KindOutput = "output" // raw output of an unstructured backend
)

// OutputMax bounds a tool result's stored output.
const OutputMax = 64 << 10

// Entry is one transcript line.
type Entry struct {
	Time   time.Time `json:"time,omitzero"`
	Kind   string    `json:"kind"`
	Step   string    `json:"step,omitempty"` // parallel step that produced it
	Role   string    `json:"role,omitempty"` // KindSent: the role briefed
	Text   string    `json:"text,omitempty"`
	Tool   string    `json:"tool,omitempty"`  // KindTool: tool name
	Input  string    `json:"input,omitempty"` // KindTool: full input (command, path or JSON)
	ID     string    `json:"id,omitempty"`    // KindTool/KindResult: pairs a call and its result
	Output string    `json:"output,omitempty"`
	Error  bool      `json:"error,omitempty"`
	PID    int       `json:"pid,omitempty"` // KindTool: the agent process that runs it
}

// Sink receives structured entries.
type Sink interface{ Emit(Entry) }

// Emit sends e to w: structured if w is a Sink, as readable text otherwise.
func Emit(w io.Writer, e Entry) {
	if w == nil {
		return
	}
	if s, ok := w.(Sink); ok {
		s.Emit(e)
		return
	}
	_, _ = io.WriteString(w, Text(e))
}

// Text renders e as the readable log line(s) bc has always written.
func Text(e Entry) string {
	var s string
	switch e.Kind {
	case KindBC:
		s = "\n[bc] " + e.Text + "\n"
	case KindPhase:
		s = "\n[bc] ── " + e.Text + " ──\n"
	case KindSent:
		s = "\n[bc] brief (" + e.Role + "):\n" + indent(e.Text) + "\n[bc] ─────\n"
	case KindAgent:
		s = e.Text + "\n"
	case KindTool:
		s = "  → " + e.Text + "\n"
	case KindResult:
		return ""
	default:
		s = e.Text
	}
	if e.Step == "" {
		return s
	}
	return prefixLines(s, "["+e.Step+"] ")
}

func indent(s string) string {
	return "  │ " + strings.ReplaceAll(strings.TrimRight(s, "\n"), "\n", "\n  │ ")
}

func prefixLines(s, p string) string {
	var b strings.Builder
	start := true
	for _, c := range s {
		if start {
			b.WriteString(p)
		}
		b.WriteRune(c)
		start = c == '\n'
	}
	return b.String()
}

// Line encodes e as one JSON line (with its newline), stamping the time.
func Line(e Entry) []byte {
	if e.Time.IsZero() {
		e.Time = time.Now()
	}
	b, _ := json.Marshal(e)
	return append(b, '\n')
}

// Encoder is a Sink and io.Writer that writes JSON lines to W. Raw writes
// become KindOutput entries.
type Encoder struct {
	mu sync.Mutex
	W  io.Writer
}

func (e *Encoder) Emit(x Entry) {
	e.mu.Lock()
	defer e.mu.Unlock()
	_, _ = e.W.Write(Line(x))
}

func (e *Encoder) Write(p []byte) (int, error) {
	e.Emit(Entry{Kind: KindOutput, Text: string(p)})
	return len(p), nil
}

// WithStep tags everything written through it with step.
func WithStep(w io.Writer, step string) io.Writer { return &stepped{w: w, step: step} }

type stepped struct {
	w    io.Writer
	step string
}

func (s *stepped) Emit(e Entry) {
	if e.Step == "" {
		e.Step = s.step
	}
	Emit(s.w, e)
}

func (s *stepped) Write(p []byte) (int, error) {
	s.Emit(Entry{Kind: KindOutput, Text: string(p)})
	return len(p), nil
}

// WithPID stamps the PID pid returns on tool calls written through it, so a
// running command can be found among the agent's child processes. pid is
// read per entry: the process may start after the writer is built. A nil w
// stays nil.
func WithPID(w io.Writer, pid func() int) io.Writer {
	if w == nil {
		return nil
	}
	return &pidded{w: w, pid: pid}
}

type pidded struct {
	w   io.Writer
	pid func() int
}

func (p *pidded) Emit(e Entry) {
	if e.Kind == KindTool && e.PID == 0 {
		e.PID = p.pid()
	}
	Emit(p.w, e)
}

func (p *pidded) Write(b []byte) (int, error) { return p.w.Write(b) }

// Truncate cuts s to at most n bytes on a rune boundary, marking the cut.
func Truncate(s string, n int) string {
	if len(s) <= n {
		return s
	}
	for n > 0 && s[n]&0xC0 == 0x80 {
		n--
	}
	return s[:n] + "\n…"
}

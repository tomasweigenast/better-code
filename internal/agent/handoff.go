package agent

import (
	"context"
	"os/exec"
	"strings"
	"sync"
	"time"

	"github.com/tomasweigenast/better-code/internal/prompts"
	"github.com/tomasweigenast/better-code/internal/tlog"
)

// Recorder keeps the tail of what an agent said and did, so another agent
// can take over its work. A nil Recorder records nothing.
type Recorder struct {
	mu    sync.Mutex
	texts []string
	tools []string
}

const (
	recordTexts   = 6
	recordTools   = 40
	recordTextMax = 1500
)

// Emit records an entry (Recorder is a tlog.Sink).
func (r *Recorder) Emit(e tlog.Entry) {
	if r == nil {
		return
	}
	r.mu.Lock()
	defer r.mu.Unlock()
	switch e.Kind {
	case tlog.KindAgent:
		t := strings.TrimSpace(e.Text)
		if t == "" {
			return
		}
		if len(t) > recordTextMax {
			t = "…" + t[len(t)-recordTextMax:]
		}
		r.texts = append(r.texts, t)
		if len(r.texts) > recordTexts {
			r.texts = r.texts[len(r.texts)-recordTexts:]
		}
	case tlog.KindTool:
		t := e.Text
		if t == "" {
			t = e.Tool
		}
		if t == "" {
			return
		}
		r.tools = append(r.tools, t)
		if len(r.tools) > recordTools {
			r.tools = r.tools[len(r.tools)-recordTools:]
		}
	}
}

func (r *Recorder) Write(p []byte) (int, error) { return len(p), nil }

// Reset forgets what was recorded (a new agent starts).
func (r *Recorder) Reset() {
	if r == nil {
		return
	}
	r.mu.Lock()
	r.texts, r.tools = nil, nil
	r.mu.Unlock()
}

// Messages and Tools return what was recorded.
func (r *Recorder) Messages() []string {
	if r == nil {
		return nil
	}
	r.mu.Lock()
	defer r.mu.Unlock()
	return append([]string(nil), r.texts...)
}

func (r *Recorder) Tools() []string {
	if r == nil {
		return nil
	}
	r.mu.Lock()
	defer r.mu.Unlock()
	return append([]string(nil), r.tools...)
}

// Handoff is what the next agent is told about the previous one.
type Handoff struct {
	Brief  string // the original brief
	From   string // the previous agent (backend[/model])
	Reason string
	Dir    string
}

// HandoffBrief renders the brief of an agent taking over rec's work.
func HandoffBrief(h Handoff, rec *Recorder) string {
	tools := rec.Tools()
	var tl string
	if len(tools) > 0 {
		tl = "- " + strings.Join(tools, "\n- ")
	}
	return prompts.Render("agent.handoff", map[string]any{
		"Brief": h.Brief, "From": h.From, "Reason": h.Reason,
		"Messages": strings.Join(rec.Messages(), "\n\n---\n\n"), "Tools": tl,
		"Changes": WorkingChanges(h.Dir),
	})
}

// WorkingChanges is `git status --short` plus `git diff --stat HEAD` of dir
// ("" when dir is not a repository or has no changes), bounded in size.
func WorkingChanges(dir string) string {
	if dir == "" {
		return ""
	}
	run := func(args ...string) string {
		ctx, cancel := context.WithTimeout(context.Background(), 3*time.Second)
		defer cancel()
		out, err := exec.CommandContext(ctx, "git", append([]string{"-C", dir}, args...)...).Output()
		if err != nil {
			return ""
		}
		return strings.TrimRight(string(out), "\n")
	}
	status := run("status", "--short")
	if status == "" {
		return ""
	}
	s := status
	if stat := run("diff", "--stat=100", "HEAD"); stat != "" {
		s += "\n\n" + stat
	}
	if len(s) > 4000 {
		s = s[:4000] + "\n[...]"
	}
	return s
}

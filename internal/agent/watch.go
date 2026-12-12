package agent

import (
	"context"
	"errors"
	"fmt"
	"io"
	"regexp"
	"strings"
	"sync"
	"time"

	"github.com/tomasweigenast/better-code/internal/tlog"
)

// Why an agent became unavailable.
const (
	Stalled    = "stalled"     // no output for the idle timeout
	UsageLimit = "usage_limit" // the backend reported a usage/rate limit
)

// Stall policies: what bc does when an agent becomes unavailable.
const (
	StallAsk      = "ask"      // pause and ask the user which agent to use
	StallFallback = "fallback" // move on to the backend's fallback chain
	StallFail     = "fail"     // fail the run
)

// ValidStallPolicy reports whether p is a known stall policy ("" is ask).
func ValidStallPolicy(p string) bool {
	switch p {
	case "", StallAsk, StallFallback, StallFail:
		return true
	}
	return false
}

// Unavailable is the error of a run whose agent hung or ran out of usage.
type Unavailable struct {
	Kind    string // Stalled | UsageLimit
	Backend string
	Detail  string
}

func (u *Unavailable) Error() string {
	what := "the agent stopped responding"
	if u.Kind == UsageLimit {
		what = "the agent hit a usage limit"
	}
	if u.Detail != "" {
		what += ": " + u.Detail
	}
	if u.Backend != "" {
		return u.Backend + ": " + what
	}
	return what
}

// AsUnavailable returns the Unavailable in err's chain, if any.
func AsUnavailable(err error) (*Unavailable, bool) {
	var u *Unavailable
	ok := errors.As(err, &u)
	return u, ok
}

// usageRe matches what CLIs print when they run out of usage or are rate limited.
var usageRe = regexp.MustCompile(`(?i)usage limit|hit your (usage )?limit|rate.?limit(ed| exceeded|_error)|quota (exceeded|exhausted)|exceeded your (current )?quota|too many requests|\b429\b|resource.?exhausted`)

// IsUsageLimit reports whether text looks like a usage or rate limit message.
func IsUsageLimit(text string) bool { return usageRe.MatchString(text) }

// UsageGrace is how long a run must stay silent after printing a usage limit
// message before it is stopped (an agent that keeps working only quoted it).
var UsageGrace = 45 * time.Second

// watcher stops a run that goes silent or reports a usage limit, and records
// what the agent did (for a handoff).
type watcher struct {
	mu      sync.Mutex
	next    io.Writer
	last    time.Time
	suspect string // usage limit text seen, waiting for the grace period
	rec     *Recorder
}

func (w *watcher) touch() { w.last = time.Now() }

func (w *watcher) Write(p []byte) (int, error) {
	w.mu.Lock()
	w.touch()
	if IsUsageLimit(string(p)) {
		w.suspect = firstMatchLine(string(p))
	}
	w.mu.Unlock()
	if w.next != nil {
		return w.next.Write(p)
	}
	return len(p), nil
}

func (w *watcher) Emit(e tlog.Entry) {
	w.mu.Lock()
	w.touch()
	if (e.Kind == tlog.KindOutput || (e.Error && e.Kind != tlog.KindResult && e.Kind != tlog.KindTool)) && IsUsageLimit(e.Text) {
		w.suspect = firstMatchLine(e.Text)
	}
	w.mu.Unlock()
	w.rec.Emit(e)
	tlog.Emit(w.next, e)
}

func firstMatchLine(s string) string {
	for _, l := range strings.Split(s, "\n") {
		if IsUsageLimit(l) {
			l = strings.TrimSpace(l)
			if len(l) > 200 {
				l = l[:197] + "..."
			}
			return l
		}
	}
	return ""
}

// watch starts watching a run: it returns the context and request to run
// with and a finish function that turns the run's result into an
// *Unavailable when the watcher stopped it (or it failed on a usage limit).
func watch(ctx context.Context, r Request, backend string) (context.Context, Request, func(string, error) (string, error)) {
	ctx, cancel := context.WithCancelCause(ctx)
	w := &watcher{next: r.Out, rec: r.Recorder}
	w.touch()
	r.Out = w
	idle := r.IdleTimeout
	grace := UsageGrace
	if idle > 0 && idle < grace {
		grace = idle
	}
	tick := time.Second
	if idle > 0 && idle/4 < tick {
		tick = max(idle/4, 10*time.Millisecond)
	}
	if grace/4 < tick {
		tick = max(grace/4, 10*time.Millisecond)
	}
	done := make(chan struct{})
	go func() {
		t := time.NewTicker(tick)
		defer t.Stop()
		for {
			select {
			case <-done:
				return
			case <-ctx.Done():
				return
			case <-t.C:
				w.mu.Lock()
				quiet, suspect := time.Since(w.last), w.suspect
				w.mu.Unlock()
				switch {
				case suspect != "" && quiet >= grace:
					cancel(&Unavailable{Kind: UsageLimit, Backend: backend, Detail: suspect})
					return
				case idle > 0 && quiet >= idle:
					cancel(&Unavailable{Kind: Stalled, Backend: backend, Detail: fmt.Sprintf("no output for %s", quiet.Round(time.Second))})
					return
				}
			}
		}
	}()
	return ctx, r, func(ans string, err error) (string, error) {
		close(done)
		defer cancel(nil)
		if u, ok := context.Cause(ctx).(*Unavailable); ok {
			return ans, u
		}
		if err != nil && ctx.Err() == nil {
			if _, ok := AsUnavailable(err); !ok && (IsUsageLimit(err.Error()) || IsUsageLimit(ans)) {
				detail := firstMatchLine(err.Error())
				if detail == "" {
					detail = firstMatchLine(ans)
				}
				return ans, &Unavailable{Kind: UsageLimit, Backend: backend, Detail: detail}
			}
		}
		return ans, err
	}
}

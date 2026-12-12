package daemon

import (
	"context"
	"encoding/json"
	"fmt"
	"os/exec"
	"regexp"
	"sort"
	"strconv"
	"strings"
	"time"

	"github.com/tomasweigenast/better-code/internal/agent"
	"github.com/tomasweigenast/better-code/internal/events"
	"github.com/tomasweigenast/better-code/internal/globalcfg"
	"github.com/tomasweigenast/better-code/internal/ipc"
	"github.com/tomasweigenast/better-code/internal/live"
	"github.com/tomasweigenast/better-code/internal/plan"
)

// liveOnly are hook events that only feed live state: they are neither
// logged nor published (they fire on every tool call).
var liveOnly = map[string]bool{"PreToolUse": true, "PostToolUse": true, ipc.EventStatusLine: true}

// stuckCheckEvery is how often sessions are checked for being stuck.
const stuckCheckEvery = 30 * time.Second

// LiveStates returns every session's live state.
func (d *Daemon) LiveStates() map[string]live.Session { return d.Live.All() }

// applyLive feeds a hook event to the live tracker. It returns the payload
// to publish (annotated with what bc knows: duplicate permission prompt,
// waiting for input, API error, diff on Stop) and whether to publish it.
func (d *Daemon) applyLive(req ipc.Request) (json.RawMessage, bool) {
	if req.Event == ipc.EventStatusLine {
		d.publishAlerts(d.Live.StatusLine(req.ID, req.Payload))
		return nil, false
	}
	d.noteClaudeID(req.ID, req.Payload)
	r := d.Live.Hook(req.ID, req.Event, req.Payload)
	go d.Live.Tail(req.ID)
	if liveOnly[req.Event] {
		return nil, false
	}
	extra := map[string]any{}
	if r.Duplicate {
		extra["bc_duplicate"] = true
	}
	if r.WaitingInput {
		extra["bc_waiting"] = true
	}
	if r.APIError {
		extra["bc_api_error"] = true
		var n struct{ Message string }
		_ = json.Unmarshal(req.Payload, &n)
		go d.stageStalled(req.ID, n.Message, agent.IsUsageLimit(n.Message))
	}
	if req.Event == "Stop" {
		dir := ""
		if s, err := d.get(req.ID); err == nil {
			dir = s.Dir
		}
		if ls, ok := d.Live.Get(req.ID); ok && ls.Dir != "" {
			dir = ls.Dir
		}
		if diff := DiffStat(dir); diff != nil {
			d.Live.SetDiff(req.ID, diff)
			extra["bc_diff"] = diff
		}
	}
	return annotate(req.Payload, extra), true
}

// annotate adds fields to a JSON object payload.
func annotate(payload json.RawMessage, extra map[string]any) json.RawMessage {
	if len(extra) == 0 {
		return payload
	}
	m := map[string]any{}
	if len(payload) > 0 && json.Unmarshal(payload, &m) != nil {
		return payload
	}
	for k, v := range extra {
		m[k] = v
	}
	b, err := json.Marshal(m)
	if err != nil {
		return payload
	}
	return b
}

func (d *Daemon) publishAlerts(as []live.Alert) {
	for _, a := range as {
		if a.Kind == "stuck" && a.Session != "" {
			go d.stageStalled(a.Session, a.Text, false)
		}
		b, _ := json.Marshal(a)
		d.Publish(events.Event{Time: time.Now(), SessionID: a.Session, Name: live.AlertEvent, Payload: b})
	}
}

// keySent clears a pending permission when bc answers its dialog.
func (d *Daemon) keySent(id string, b []byte) { d.Live.KeySent(id, b) }

var diffTotals = regexp.MustCompile(`(\d+) files? changed(?:, (\d+) insertions?\(\+\))?(?:, (\d+) deletions?\(-\))?`)

// DiffStat is `git diff --stat HEAD` of dir, or nil (not a repo, no changes).
func DiffStat(dir string) *live.Diff {
	if dir == "" {
		return nil
	}
	ctx, cancel := context.WithTimeout(context.Background(), 2*time.Second)
	defer cancel()
	out, err := exec.CommandContext(ctx, "git", "-C", dir, "diff", "--stat=80", "HEAD").Output()
	if err != nil {
		return nil
	}
	return parseDiffStat(string(out))
}

func parseDiffStat(out string) *live.Diff {
	out = strings.TrimRight(out, "\n")
	if out == "" {
		return nil
	}
	lines := strings.Split(out, "\n")
	m := diffTotals.FindStringSubmatch(lines[len(lines)-1])
	if m == nil {
		return nil
	}
	d := &live.Diff{}
	d.Files, _ = strconv.Atoi(m[1])
	d.Added, _ = strconv.Atoi(m[2])
	d.Removed, _ = strconv.Atoi(m[3])
	if len(lines) > 21 { // keep the message short: first files + totals
		lines = append(append(lines[:20:20], fmt.Sprintf(" … %d more", len(lines)-21)), lines[len(lines)-1])
	}
	d.Stat = strings.Join(lines, "\n")
	return d
}

// stuckAfter is how long a working session may go silent before it is
// reported stuck (global config stuck_minutes; default 10, < 0 disables).
func stuckAfter() time.Duration {
	cfg, err := globalcfg.Load()
	if err != nil {
		return 10 * time.Minute
	}
	return cfg.StuckAfter()
}

// watchLive checks for stuck sessions and sends a summary when a plan
// finishes, until ctx is done.
func (d *Daemon) watchLive(ctx context.Context) {
	ch, cancel := d.Bus.Subscribe()
	defer cancel()
	summarized := map[string]bool{}
	for _, s := range d.Plans.Snapshot() {
		if s.Complete() {
			summarized[s.ID] = true
		}
	}
	t := time.NewTicker(stuckCheckEvery)
	defer t.Stop()
	for {
		select {
		case <-ctx.Done():
			return
		case <-t.C:
			outputs := map[string]uint64{}
			for _, s := range d.Sessions() {
				if s.Running {
					outputs[s.ID] = s.Output
				}
			}
			d.publishAlerts(d.Live.Check(outputs, stuckAfter()))
		case e, ok := <-ch:
			if !ok {
				return
			}
			if e.Name != plan.EventName {
				continue
			}
			for _, s := range d.Plans.Snapshot() {
				if summarized[s.ID] || !s.Complete() {
					continue
				}
				summarized[s.ID] = true
				d.publishAlerts([]live.Alert{{Kind: "plan_summary", Text: PlanSummary(&s, d.Live.All())}})
			}
		}
	}
}

// PlanSummary describes a finished plan: duration, cost, tokens and the
// stages that needed more than one attempt.
func PlanSummary(s *plan.State, ls map[string]live.Session) string {
	var first, last time.Time
	var cost float64
	var tokens int64
	var retried []string
	for id, st := range s.Stages {
		if !st.Started.IsZero() && (first.IsZero() || st.Started.Before(first)) {
			first = st.Started
		}
		if st.Ended.After(last) {
			last = st.Ended
		}
		if l, ok := ls[st.Session]; ok && st.Session != "" {
			cost += l.Cost
			tokens += l.InputTokens + l.OutputTokens
		}
		if st.Attempts > 1 {
			retried = append(retried, fmt.Sprintf("%s (%d)", id, st.Attempts))
		}
	}
	title := s.ID
	if s.Plan != nil && s.Plan.Title != "" {
		title += " — " + s.Plan.Title
	}
	parts := []string{fmt.Sprintf("plan %s finished: %d stages", title, len(s.Stages))}
	if !first.IsZero() && last.After(first) {
		parts = append(parts, "took "+last.Sub(first).Round(time.Second).String())
	}
	if cost > 0 {
		parts = append(parts, fmt.Sprintf("cost $%.2f", cost))
	}
	if tokens > 0 {
		parts = append(parts, fmt.Sprintf("%dk tokens", tokens/1000))
	}
	if len(retried) > 0 {
		sort.Strings(retried)
		parts = append(parts, "retried: "+strings.Join(retried, ", "))
	}
	return strings.Join(parts, ", ")
}

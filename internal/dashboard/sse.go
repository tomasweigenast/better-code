package dashboard

import (
	"bytes"
	"encoding/base64"
	"encoding/json"
	"fmt"
	"io"
	"net/http"
	"os"
	"time"

	"github.com/tomasweigenast/better-code/internal/delegation"
	"github.com/tomasweigenast/better-code/internal/events"
	"github.com/tomasweigenast/better-code/internal/plan"
)

// backlogMax bounds the replay of a headless stage's log; replayMax is how
// many logged events a new event stream starts with.
const (
	backlogMax = 256 << 10
	replayMax  = 200
)

// recentEvents returns the last n events of the daemon's log, oldest first.
func recentEvents(path string, n int) [][]byte {
	if path == "" {
		return nil
	}
	b := tail(path, backlogMax)
	lines := bytes.Split(b, []byte("\n"))
	if len(b) == backlogMax && len(lines) > 0 {
		lines = lines[1:] // first line may be cut
	}
	var out [][]byte
	for i := len(lines) - 1; i >= 0 && len(out) < n; i-- {
		if json.Valid(lines[i]) && len(bytes.TrimSpace(lines[i])) > 0 {
			out = append(out, lines[i])
		}
	}
	for i, j := 0, len(out)-1; i < j; i, j = i+1, j-1 {
		out[i], out[j] = out[j], out[i]
	}
	return out
}

type sse struct {
	w http.ResponseWriter
	f http.Flusher
}

func startSSE(w http.ResponseWriter) (*sse, bool) {
	f, ok := w.(http.Flusher)
	if !ok {
		httpError(w, http.StatusInternalServerError, "streaming unsupported")
		return nil, false
	}
	h := w.Header()
	h.Set("Content-Type", "text/event-stream")
	h.Set("Cache-Control", "no-store")
	h.Set("X-Accel-Buffering", "no")
	w.WriteHeader(http.StatusOK)
	f.Flush()
	return &sse{w: w, f: f}, true
}

func (s *sse) send(event string, data []byte) error {
	var buf bytes.Buffer
	if event != "" {
		fmt.Fprintf(&buf, "event: %s\n", event)
	}
	for _, line := range bytes.Split(data, []byte("\n")) {
		buf.WriteString("data: ")
		buf.Write(line)
		buf.WriteByte('\n')
	}
	buf.WriteByte('\n')
	if _, err := s.w.Write(buf.Bytes()); err != nil {
		return err
	}
	s.f.Flush()
	return nil
}

func (s *sse) ping() error {
	if _, err := io.WriteString(s.w, ": ping\n\n"); err != nil {
		return err
	}
	s.f.Flush()
	return nil
}

func (s *sse) chunk(p []byte) error {
	return s.send("data", []byte(base64.StdEncoding.EncodeToString(p)))
}

// events streams bus events (except live stage output) as JSON.
func (s *Server) events(w http.ResponseWriter, r *http.Request) {
	ch, cancel := s.b.Subscribe()
	defer cancel()
	out, ok := startSSE(w)
	if !ok {
		return
	}
	tick := time.NewTicker(s.Heartbeat)
	defer tick.Stop()
	for _, b := range recentEvents(s.EventLog, replayMax) {
		if out.send("", b) != nil {
			return
		}
	}
	if out.send("hello", []byte(`{}`)) != nil {
		return
	}
	for {
		select {
		case <-r.Context().Done():
			return
		case <-tick.C:
			if out.ping() != nil {
				return
			}
		case e, ok := <-ch:
			if !ok {
				return
			}
			if e.Name == plan.OutputEvent || e.Name == delegation.OutputEvent {
				continue
			}
			b, _ := json.Marshal(e)
			if out.send("", b) != nil {
				return
			}
		}
	}
}

// stream sends an agent's output: the backlog, then live chunks (base64), then
// an "exit" event. PTY sessions use the session's ring buffer; headless plan
// stages replay their output.log and follow bc.plan.output.
func (s *Server) stream(w http.ResponseWriter, r *http.Request) {
	id := r.PathValue("id")
	backlog, live, cancel, err := s.b.Attach(id)
	if err != nil {
		backlog, live, cancel, err = s.b.AttachDelegation(id)
		if err != nil {
			s.streamHeadless(w, r, id)
			return
		}
	}
	defer cancel()
	out, ok := startSSE(w)
	if !ok {
		return
	}
	if len(backlog) > 0 && out.chunk(backlog) != nil {
		return
	}
	tick := time.NewTicker(s.Heartbeat)
	defer tick.Stop()
	for {
		select {
		case <-r.Context().Done():
			return
		case <-tick.C:
			if out.ping() != nil {
				return
			}
		case p, ok := <-live:
			if !ok {
				_ = out.send("exit", []byte(`{}`))
				return
			}
			if out.chunk(p) != nil {
				return
			}
		}
	}
}

func (s *Server) findStage(id string) (*plan.State, string, bool) {
	ps := s.b.PlanStates()
	for i := range ps {
		for name, st := range ps[i].Stages {
			if st.Session == id || PrepID(ps[i].ID, name) == id {
				return &ps[i], name, true
			}
		}
	}
	return nil, "", false
}

func (s *Server) streamHeadless(w http.ResponseWriter, r *http.Request, id string) {
	p, stage, ok := s.findStage(id)
	if !ok {
		httpError(w, http.StatusNotFound, fmt.Sprintf("no such agent %q", id))
		return
	}
	ch, cancel := s.b.Subscribe()
	defer cancel()
	out, ok := startSSE(w)
	if !ok {
		return
	}
	if b := stageBacklog(p, stage); len(b) > 0 && out.chunk(b) != nil {
		return
	}
	tick := time.NewTicker(s.Heartbeat)
	defer tick.Stop()
	for {
		select {
		case <-r.Context().Done():
			return
		case <-tick.C:
			if out.ping() != nil {
				return
			}
		case e, ok := <-ch:
			if !ok {
				return
			}
			if !stageEvent(e, p.ID, stage) {
				continue
			}
			var n plan.Notice
			if json.Unmarshal(e.Payload, &n) != nil {
				continue
			}
			if e.Name == plan.OutputEvent {
				if n.Data != "" && out.chunk([]byte(n.Data)) != nil {
					return
				}
				continue
			}
			if n.Status != "" && n.Status != plan.Running && n.Status != plan.Pending {
				_ = out.send("exit", []byte(`{}`))
				return
			}
		}
	}
}

func stageEvent(e events.Event, planID, stage string) bool {
	if e.Name != plan.OutputEvent && e.Name != plan.EventName {
		return false
	}
	var n plan.Notice
	return json.Unmarshal(e.Payload, &n) == nil && n.Plan == planID && n.Stage == stage
}

// stageBacklog is the end of a stage's transcript (JSON lines, starting at a
// whole line), or of its plain output.log for stages run before transcripts.
func stageBacklog(p *plan.State, stage string) []byte {
	path := plan.EntriesPath(p, stage)
	if _, err := os.Stat(path); err != nil {
		return tail(plan.LogPath(p, stage), backlogMax)
	}
	b := tail(path, backlogMax)
	if fi, err := os.Stat(path); err == nil && fi.Size() > backlogMax {
		if i := bytes.IndexByte(b, '\n'); i >= 0 {
			b = b[i+1:]
		}
	}
	return b
}

// tail returns at most max bytes from the end of a file.
func tail(path string, max int64) []byte {
	f, err := os.Open(path)
	if err != nil {
		return nil
	}
	defer f.Close()
	fi, err := f.Stat()
	if err != nil {
		return nil
	}
	if off := fi.Size() - max; off > 0 {
		if _, err := f.Seek(off, io.SeekStart); err != nil {
			return nil
		}
	}
	b, _ := io.ReadAll(f)
	return b
}

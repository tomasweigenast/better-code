package main

import (
	"crypto/rand"
	"encoding/hex"
	"encoding/json"
	"sync"
	"time"

	"github.com/tomasweigenast/better-code/internal/client"
	"github.com/tomasweigenast/better-code/internal/delegation"
	"github.com/tomasweigenast/better-code/internal/ipc"
	"github.com/tomasweigenast/better-code/internal/tlog"
)

const (
	reportTimeout  = 500 * time.Millisecond
	reportInterval = 300 * time.Millisecond
	reportChunk    = 16 << 10
)

// delegateReporter tells the daemon about a `bc delegate` run so the dashboard
// can show it. It is strictly best-effort: the daemon is never started, calls
// have a short timeout, and the first failure turns reporting off for good.
// It is an io.Writer that never blocks the backend (output is batched and sent
// from a background goroutine).
type delegateReporter struct {
	info delegation.Info

	mu      sync.Mutex
	pending []byte
	off     bool

	stop chan struct{}
	done chan struct{}
}

func newDelegateReporter(info delegation.Info) *delegateReporter {
	var b [6]byte
	_, _ = rand.Read(b[:])
	info.ID = "dg-" + hex.EncodeToString(b[:])
	info.Started = time.Now()
	info.Brief = delegation.Truncate(info.Brief, delegation.BriefMax)
	r := &delegateReporter{info: info, stop: make(chan struct{}), done: make(chan struct{})}
	r.call(delegation.EventName, delegation.Notice{Action: "start", Info: info})
	if r.disabled() {
		close(r.done)
		return r
	}
	go r.loop()
	return r
}

func (r *delegateReporter) disabled() bool {
	r.mu.Lock()
	defer r.mu.Unlock()
	return r.off
}

// call sends one event; any failure disables further reporting.
func (r *delegateReporter) call(event string, v any) {
	if r.disabled() {
		return
	}
	b, err := json.Marshal(v)
	if err == nil {
		var resp *ipc.Response
		resp, err = client.DoTimeout(ipc.Request{Op: ipc.OpDelegate, ID: r.info.Parent, Event: event, Payload: b}, reportTimeout)
		if err == nil && !resp.OK {
			err = errNotOK
		}
	}
	if err != nil {
		r.mu.Lock()
		r.off, r.pending = true, nil
		r.mu.Unlock()
	}
}

type reportErr string

func (e reportErr) Error() string { return string(e) }

const errNotOK = reportErr("daemon rejected report")

// Emit buffers a transcript entry (a JSON line) for the next flush.
func (r *delegateReporter) Emit(e tlog.Entry) {
	line := tlog.Line(e)
	r.mu.Lock()
	if !r.off {
		r.pending = append(r.pending, line...)
		if over := len(r.pending) - delegation.BufferMax; over > 0 {
			r.pending = r.pending[over:]
		}
	}
	r.mu.Unlock()
}

// Write buffers raw backend output as an output entry.
func (r *delegateReporter) Write(p []byte) (int, error) {
	r.Emit(tlog.Entry{Kind: tlog.KindOutput, Text: string(p)})
	return len(p), nil
}

func (r *delegateReporter) flush() {
	r.mu.Lock()
	data := r.pending
	r.pending = nil
	r.mu.Unlock()
	for len(data) > 0 {
		n := min(len(data), reportChunk)
		r.call(delegation.OutputEvent, delegation.Chunk{ID: r.info.ID, Data: string(data[:n])})
		data = data[n:]
	}
}

func (r *delegateReporter) loop() {
	defer close(r.done)
	t := time.NewTicker(reportInterval)
	defer t.Stop()
	for {
		select {
		case <-t.C:
			r.flush()
		case <-r.stop:
			return
		}
	}
}

// Finish flushes the remaining output and reports the result.
func (r *delegateReporter) Finish(answer string, err error) {
	close(r.stop)
	<-r.done
	if r.disabled() {
		return
	}
	r.flush()
	end := r.info
	end.Ended = time.Now()
	end.OK = err == nil
	if err != nil {
		end.Error = delegation.Truncate(err.Error(), delegation.AnswerMax)
	}
	end.Answer = delegation.Truncate(answer, delegation.AnswerMax)
	r.call(delegation.EventName, delegation.Notice{Action: "end", Info: end})
}

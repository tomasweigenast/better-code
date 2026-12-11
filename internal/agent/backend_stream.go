package agent

import (
	"bytes"
	"io"
	"sync"

	"github.com/tomasweigenast/better-code/internal/tlog"
)

// backendStream sends complete JSONL events to the backend's transcript renderer.
type backendStream struct {
	out         io.Writer
	render      func(*backendStream, []byte)
	quietStderr bool
	mu          sync.Mutex // stdout and stderr share the transcript
	pending     []byte
	lastMessage string
	failure     string
}

func (s *backendStream) Write(p []byte) (int, error) {
	size := len(p)
	for len(p) > 0 {
		end := bytes.IndexByte(p, '\n')
		if end < 0 {
			s.pending = append(s.pending, p...)
			break
		}
		if len(s.pending) == 0 {
			s.render(s, p[:end])
		} else {
			s.pending = append(s.pending, p[:end]...)
			s.render(s, s.pending)
			s.pending = s.pending[:0]
		}
		p = p[end+1:]
	}
	return size, nil
}

func (s *backendStream) flush() {
	if len(s.pending) > 0 {
		s.render(s, s.pending)
		s.pending = nil
	}
}

func (s *backendStream) emit(entry tlog.Entry) {
	s.mu.Lock()
	defer s.mu.Unlock()
	tlog.Emit(s.out, entry)
}

type backendStderr struct{ stream *backendStream }

func (w backendStderr) Write(p []byte) (int, error) {
	w.stream.mu.Lock()
	defer w.stream.mu.Unlock()
	return w.stream.out.Write(p)
}

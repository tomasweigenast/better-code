package session

import (
	"fmt"
	"io"
	"os"
	"os/exec"
	"sync"
	"sync/atomic"
	"time"

	"github.com/creack/pty"
)

const ringSize = 256 << 10

// Info is a serializable snapshot of a session.
type Info struct {
	ID      string    `json:"id"`
	Name    string    `json:"name,omitempty"`
	Dir     string    `json:"dir"`
	Command []string  `json:"command"`
	Started time.Time `json:"started"`
	Running bool      `json:"running"`
	Exit    int       `json:"exit"`
	Rows    uint16    `json:"rows"`
	Cols    uint16    `json:"cols"`
	Output  uint64    `json:"output"` // total bytes of output so far
	// Attached counts terminal clients (bc attach) connected right now.
	Attached int `json:"attached"`
	// Resumed is set when a restarted daemon brought the session back.
	Resumed bool `json:"resumed,omitempty"`
}

// Session is a process attached to a PTY with fan-out of its output.
type Session struct {
	attached atomic.Int32
	ID       string
	Dir      string
	Command  []string
	Started  time.Time
	Resumed  bool // set before the session is shared

	cmd  *exec.Cmd
	ptmx *os.File
	ring *Ring
	tee  io.Writer

	mu      sync.Mutex
	name    string
	subs    map[chan []byte]struct{}
	done    chan struct{}
	exit    int
	running bool
	rows    uint16
	cols    uint16
	output  atomic.Uint64
}

// Start spawns command in dir under a new PTY. Output is also copied to tee,
// if given (e.g. a log file).
func Start(id, dir string, command []string, env []string, rows, cols uint16, tee ...io.Writer) (*Session, error) {
	if len(command) == 0 {
		return nil, fmt.Errorf("empty command")
	}
	cmd := exec.Command(command[0], command[1:]...)
	cmd.Dir = dir
	cmd.Env = append(os.Environ(), env...)
	cmd.Env = append(cmd.Env, "BC_SESSION_ID="+id)
	if rows == 0 || cols == 0 {
		rows, cols = 40, 120
	}
	ptmx, err := pty.StartWithSize(cmd, &pty.Winsize{Rows: rows, Cols: cols})
	if err != nil {
		return nil, err
	}
	s := &Session{
		ID: id, Dir: dir, Command: command, Started: time.Now(),
		cmd: cmd, ptmx: ptmx, ring: NewRing(ringSize),
		subs: map[chan []byte]struct{}{}, done: make(chan struct{}), running: true,
		rows: rows, cols: cols,
	}
	if len(tee) > 0 {
		s.tee = tee[0]
	}
	go s.pump()
	return s, nil
}

func (s *Session) pump() {
	buf := make([]byte, 32<<10)
	for {
		n, err := s.ptmx.Read(buf)
		if n > 0 {
			chunk := append([]byte(nil), buf[:n]...)
			s.output.Add(uint64(n))
			s.ring.Write(chunk)
			if s.tee != nil {
				_, _ = s.tee.Write(chunk)
			}
			s.mu.Lock()
			for ch := range s.subs {
				select {
				case ch <- chunk:
				default: // slow subscriber: drop rather than stall the PTY
				}
			}
			s.mu.Unlock()
		}
		if err != nil {
			break
		}
	}
	err := s.cmd.Wait()
	s.mu.Lock()
	s.running = false
	if err != nil {
		s.exit = 1
		if ee, ok := err.(*exec.ExitError); ok {
			s.exit = ee.ExitCode()
		}
	}
	for ch := range s.subs {
		close(ch)
	}
	s.subs = map[chan []byte]struct{}{}
	s.mu.Unlock()
	_ = s.ptmx.Close()
	close(s.done)
}

// Subscribe returns the backlog and a channel with subsequent output. The
// channel is closed when the process exits. Call the returned func to stop.
func (s *Session) Subscribe() (backlog []byte, out <-chan []byte, cancel func()) {
	ch := make(chan []byte, 256)
	s.mu.Lock()
	backlog = s.ring.Snapshot()
	if !s.running {
		close(ch)
	} else {
		s.subs[ch] = struct{}{}
	}
	s.mu.Unlock()
	return backlog, ch, func() {
		s.mu.Lock()
		if _, ok := s.subs[ch]; ok {
			delete(s.subs, ch)
			close(ch)
		}
		s.mu.Unlock()
	}
}

// Write injects raw input into the PTY.
func (s *Session) Write(p []byte) (int, error) { return s.ptmx.Write(p) }

// Paste injects text using bracketed paste so multi-line prompts are not
// submitted line by line, then optionally presses Enter.
func (s *Session) Paste(text string, enter bool) error {
	if _, err := io.WriteString(s.ptmx, "\x1b[200~"+text+"\x1b[201~"); err != nil {
		return err
	}
	if enter {
		// Give the TUI time to ingest the paste; longer pastes need longer.
		time.Sleep(min(150*time.Millisecond+time.Duration(len(text)/20)*time.Millisecond, time.Second))
		_, err := io.WriteString(s.ptmx, "\r")
		return err
	}
	return nil
}

func (s *Session) Resize(rows, cols uint16) error {
	if err := pty.Setsize(s.ptmx, &pty.Winsize{Rows: rows, Cols: cols}); err != nil {
		return err
	}
	s.mu.Lock()
	s.rows, s.cols = rows, cols
	s.mu.Unlock()
	return nil
}

func (s *Session) Kill() {
	if s.cmd.Process != nil {
		_ = s.cmd.Process.Kill()
	}
}

func (s *Session) Done() <-chan struct{} { return s.done }

// Name is the session's display name ("" if unnamed).
func (s *Session) Name() string {
	s.mu.Lock()
	defer s.mu.Unlock()
	return s.name
}

// SetName changes the session's display name.
func (s *Session) SetName(name string) {
	s.mu.Lock()
	s.name = name
	s.mu.Unlock()
}

func (s *Session) Info() Info {
	s.mu.Lock()
	defer s.mu.Unlock()
	return Info{ID: s.ID, Name: s.name, Dir: s.Dir, Command: s.Command, Started: s.Started, Running: s.running, Exit: s.exit,
		Rows: s.rows, Cols: s.cols, Output: s.output.Load(), Attached: int(s.attached.Load()), Resumed: s.Resumed}
}

// AddAttached tracks terminal clients (bc attach) connecting and leaving.
func (s *Session) AddAttached(delta int32) { s.attached.Add(delta) }

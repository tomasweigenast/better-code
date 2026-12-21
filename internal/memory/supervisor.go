package memory

import (
	"context"
	"errors"
	"fmt"
	"log/slog"
	"os"
	"os/exec"
	"path/filepath"
	"strconv"
	"strings"
	"sync"
	"syscall"
	"time"
)

// State is what the supervisor knows about its engram process.
type State struct {
	Running  bool      `json:"running"`
	PID      int       `json:"pid,omitempty"`
	Version  string    `json:"version"`
	Socket   string    `json:"socket"`
	Error    string    `json:"error,omitempty"`
	Restarts int       `json:"restarts"`
	Since    time.Time `json:"since,omitempty"`
}

// Supervisor runs one `engram serve` under bc's control: it starts it,
// watches its health, restarts it when it dies (with a growing delay) and
// stops it when its context ends. A crashed bc leaves the engram process
// behind; the next Supervisor kills it first (see the pid file).
type Supervisor struct {
	Home string // BC_HOME
	Bin  string // engram binary
	Log  *slog.Logger
	// OnReady is called with a store when engram answers its health check,
	// and with nil when it goes down or stops.
	OnReady func(*Engram)
	// OnState is called on every change of State.
	OnState func(State)
	// Backoff is the first restart delay (default 1s, capped at 1 minute).
	Backoff time.Duration
	// HealthEvery is how often a running engram is checked (default 10s).
	HealthEvery time.Duration

	mu    sync.Mutex
	state State
}

// Dir is the supervisor's directory (binary, data, socket, pid file, log).
func (s *Supervisor) dir() string { return Dir(s.Home) }

// SocketPath is the engram socket under home.
func SocketPath(home string) string { return filepath.Join(Dir(home), "engram.sock") }

func (s *Supervisor) set(st State) {
	s.mu.Lock()
	s.state = st
	s.mu.Unlock()
	if s.OnState != nil {
		s.OnState(st)
	}
}

// State returns the current state.
func (s *Supervisor) State() State {
	s.mu.Lock()
	defer s.mu.Unlock()
	return s.state
}

// Run supervises engram until ctx is done.
func (s *Supervisor) Run(ctx context.Context) error {
	sock := SocketPath(s.Home)
	if len(sock) > 100 {
		return fmt.Errorf("memory: socket path too long for a Unix socket (%d bytes): %s", len(sock), sock)
	}
	if err := os.MkdirAll(s.dir(), 0o700); err != nil {
		return err
	}
	backoff := s.Backoff
	if backoff <= 0 {
		backoff = time.Second
	}
	restarts := 0
	for {
		err := s.runOnce(ctx, sock)
		if ctx.Err() != nil {
			s.set(State{Socket: sock, Version: EngramVersion})
			if s.OnReady != nil {
				s.OnReady(nil)
			}
			return nil
		}
		restarts++
		msg := "engram stopped"
		if err != nil {
			msg = err.Error()
		}
		s.log().Warn("memory: engram down, restarting", "err", msg, "in", backoff)
		s.set(State{Socket: sock, Version: EngramVersion, Error: msg, Restarts: restarts})
		if s.OnReady != nil {
			s.OnReady(nil)
		}
		select {
		case <-ctx.Done():
			return nil
		case <-time.After(backoff):
		}
		if backoff *= 2; backoff > time.Minute {
			backoff = time.Minute
		}
	}
}

func (s *Supervisor) log() *slog.Logger {
	if s.Log != nil {
		return s.Log
	}
	return slog.Default()
}

// runOnce starts engram, waits until it is healthy, and waits until it exits
// or ctx is done (then it stops it). It returns why the process ended.
func (s *Supervisor) runOnce(ctx context.Context, sock string) error {
	killOrphan(s.dir(), s.Bin, s.log())
	_ = os.Remove(sock)
	dataDir := filepath.Join(s.dir(), "data")
	home := filepath.Join(s.dir(), "home")
	for _, d := range []string{dataDir, home} {
		if err := os.MkdirAll(d, 0o700); err != nil {
			return err
		}
	}
	logf, err := os.OpenFile(filepath.Join(s.dir(), "engram.log"), os.O_CREATE|os.O_WRONLY|os.O_APPEND, 0o600)
	if err != nil {
		return err
	}
	defer logf.Close()

	cmd := exec.Command(s.Bin, "serve")
	cmd.SysProcAttr = &syscall.SysProcAttr{Setpgid: true}
	cmd.Env = append(engramEnv(os.Environ()), "ENGRAM_DATA_DIR="+dataDir, "ENGRAM_SOCKET="+sock,
		"ENGRAM_NO_UPDATE_CHECK=1", "HOME="+home)
	cmd.Stdout, cmd.Stderr = logf, logf
	if err := cmd.Start(); err != nil {
		return fmt.Errorf("memory: start engram: %w", err)
	}
	pid := cmd.Process.Pid
	pidFile := filepath.Join(s.dir(), "engram.pid")
	_ = os.WriteFile(pidFile, []byte(strconv.Itoa(pid)+"\n"), 0o600)
	exited := make(chan error, 1)
	go func() { exited <- cmd.Wait() }()

	e := NewEngram(sock)
	defer func() { _ = os.Remove(pidFile) }()
	if err := waitHealthy(ctx, e, exited); err != nil {
		stopGroup(pid, exited)
		return err
	}
	st := State{Running: true, PID: pid, Socket: sock, Version: EngramVersion, Since: time.Now()}
	if old := s.State(); !old.Running && old.Restarts > 0 {
		st.Restarts = old.Restarts
	}
	s.set(st)
	if s.OnReady != nil {
		s.OnReady(e)
	}
	s.log().Info("memory: engram ready", "pid", pid, "socket", sock)

	every := s.HealthEvery
	if every <= 0 {
		every = 10 * time.Second
	}
	tick := time.NewTicker(every)
	defer tick.Stop()
	fails := 0
	for {
		select {
		case <-ctx.Done():
			stopGroup(pid, exited)
			return nil
		case err := <-exited:
			if err == nil {
				err = errors.New("engram exited")
			}
			return err
		case <-tick.C:
			hc, cancel := context.WithTimeout(ctx, 3*time.Second)
			err := e.Health(hc)
			cancel()
			if err == nil {
				fails = 0
				continue
			}
			if fails++; fails >= 3 {
				stopGroup(pid, exited)
				return fmt.Errorf("engram not answering: %v", err)
			}
		}
	}
}

// waitHealthy polls engram until it answers, the process exits, or the
// deadline passes.
func waitHealthy(ctx context.Context, e *Engram, exited <-chan error) error {
	deadline := time.NewTimer(15 * time.Second)
	defer deadline.Stop()
	tick := time.NewTicker(100 * time.Millisecond)
	defer tick.Stop()
	for {
		hc, cancel := context.WithTimeout(ctx, time.Second)
		err := e.Health(hc)
		cancel()
		if err == nil {
			return nil
		}
		select {
		case <-ctx.Done():
			return ctx.Err()
		case err := <-exited:
			if err == nil {
				err = errors.New("exited")
			}
			return fmt.Errorf("memory: engram did not start: %v", err)
		case <-deadline.C:
			return errors.New("memory: engram did not answer its health check in 15s")
		case <-tick.C:
		}
	}
}

// stopGroup terminates engram and its process group: SIGTERM, then SIGKILL
// after three seconds.
func stopGroup(pid int, exited <-chan error) {
	_ = syscall.Kill(-pid, syscall.SIGTERM)
	select {
	case <-exited:
	case <-time.After(3 * time.Second):
		_ = syscall.Kill(-pid, syscall.SIGKILL)
		select {
		case <-exited:
		case <-time.After(2 * time.Second):
		}
	}
}

// killOrphan stops an engram left behind by a previous bc process, if the
// pid file names a live process that is our engram binary.
func killOrphan(dir, bin string, log *slog.Logger) {
	pidFile := filepath.Join(dir, "engram.pid")
	b, err := os.ReadFile(pidFile)
	if err != nil {
		return
	}
	defer os.Remove(pidFile)
	pid, err := strconv.Atoi(strings.TrimSpace(string(b)))
	if err != nil || pid <= 1 {
		return
	}
	if !strings.Contains(processCommand(pid), bin) {
		return // the pid was reused by something else
	}
	log.Warn("memory: stopping engram left by a previous bc", "pid", pid)
	_ = syscall.Kill(-pid, syscall.SIGTERM)
	for i := 0; i < 30; i++ {
		if syscall.Kill(pid, 0) != nil {
			return
		}
		time.Sleep(100 * time.Millisecond)
	}
	_ = syscall.Kill(-pid, syscall.SIGKILL)
}

// processCommand is the command line of pid ("" when it is not running).
func processCommand(pid int) string {
	out, err := exec.Command("ps", "-o", "command=", "-p", strconv.Itoa(pid)).Output()
	if err != nil {
		return ""
	}
	return strings.TrimSpace(string(out))
}

// engramEnv is the environment of the engram process: the caller's without
// any ENGRAM_* setting, which would point engram at another store.
func engramEnv(env []string) []string {
	out := make([]string, 0, len(env))
	for _, kv := range env {
		if strings.HasPrefix(kv, "ENGRAM_") || strings.HasPrefix(kv, "HOME=") {
			continue
		}
		out = append(out, kv)
	}
	return out
}

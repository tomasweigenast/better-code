// Package client talks to the daemon from the bc CLI.
package client

import (
	"bufio"
	"context"
	"encoding/json"
	"fmt"
	"net"
	"os"
	"os/exec"
	"os/signal"
	"syscall"
	"time"

	"golang.org/x/term"

	"github.com/tomasweigenast/better-code/internal/ipc"
)

// DetachKey is Ctrl-].
const DetachKey = 0x1d

func dial() (net.Conn, error) { return net.Dial("unix", ipc.SocketPath()) }

// EnsureDaemon starts a detached daemon if none is listening.
func EnsureDaemon() error {
	if c, err := dial(); err == nil {
		_ = c.Close()
		if !outdated() {
			return nil
		}
	}
	exe, err := os.Executable()
	if err != nil {
		return err
	}
	if err := os.MkdirAll(ipc.Home(), 0o700); err != nil {
		return err
	}
	logf, err := os.OpenFile(ipc.Home()+"/daemon.log", os.O_CREATE|os.O_APPEND|os.O_WRONLY, 0o600)
	if err != nil {
		return err
	}
	cmd := exec.Command(exe, "daemon")
	cmd.Stdout, cmd.Stderr = logf, logf
	cmd.SysProcAttr = &syscall.SysProcAttr{Setsid: true}
	if err := cmd.Start(); err != nil {
		return err
	}
	_ = cmd.Process.Release()
	for i := 0; i < 50; i++ {
		time.Sleep(100 * time.Millisecond)
		if c, err := dial(); err == nil {
			_ = c.Close()
			return nil
		}
	}
	return fmt.Errorf("daemon did not start; see %s/daemon.log", ipc.Home())
}

// Version is this binary's bc version (set by main).
var Version = "dev"

// outdated reports whether the running daemon is from another bc version and
// stops it so the caller starts the new one. With sessions running it only
// warns: restarting would interrupt them (bc daemon restart does it anyway).
func outdated() bool {
	if Version == "dev" {
		return false
	}
	resp, err := Do(ipc.Request{Op: ipc.OpVersion})
	if err != nil || resp.Version == Version {
		return false
	}
	for _, s := range resp.Sessions {
		if s.Running {
			fmt.Fprintf(os.Stderr, "bc: the daemon runs bc %s, this is %s; run `bc daemon restart` to update it (running sessions are resumed)\n", orUnknown(resp.Version), Version)
			return false
		}
	}
	fmt.Fprintf(os.Stderr, "bc: restarting the daemon (%s -> %s)\n", orUnknown(resp.Version), Version)
	return StopDaemon() == nil
}

func orUnknown(v string) string {
	if v == "" {
		return "an older version"
	}
	return v
}

// StopDaemon asks the daemon to exit and waits until it is gone. It returns
// nil if no daemon was running.
func StopDaemon() error {
	if c, err := dial(); err != nil {
		return nil
	} else {
		_ = c.Close()
	}
	if _, err := Do(ipc.Request{Op: ipc.OpStop}); err != nil {
		return err
	}
	for i := 0; i < 100; i++ {
		time.Sleep(100 * time.Millisecond)
		c, err := dial()
		if err != nil {
			return nil
		}
		_ = c.Close()
	}
	return fmt.Errorf("daemon did not stop; see %s/daemon.log", ipc.Home())
}

// Do performs a one-shot request.
func Do(req ipc.Request) (*ipc.Response, error) {
	c, err := dial()
	if err != nil {
		return nil, fmt.Errorf("daemon not running: %w", err)
	}
	defer c.Close()
	if err := send(c, req); err != nil {
		return nil, err
	}
	return ipc.ReadResponse(bufio.NewReader(c))
}

// DoContext performs a one-shot request and closes the connection on cancellation.
func DoContext(ctx context.Context, req ipc.Request) (*ipc.Response, error) {
	c, err := (&net.Dialer{}).DialContext(ctx, "unix", ipc.SocketPath())
	if err != nil {
		return nil, err
	}
	defer c.Close()
	stop := context.AfterFunc(ctx, func() { _ = c.Close() })
	defer stop()
	if err := send(c, req); err != nil {
		return nil, err
	}
	return ipc.ReadResponse(bufio.NewReader(c))
}

// DoTimeout is Do with a deadline for connecting and for the whole exchange. It
// never starts the daemon; callers treat failure as "daemon not available".
func DoTimeout(req ipc.Request, timeout time.Duration) (*ipc.Response, error) {
	c, err := net.DialTimeout("unix", ipc.SocketPath(), timeout)
	if err != nil {
		return nil, fmt.Errorf("daemon not running: %w", err)
	}
	defer c.Close()
	_ = c.SetDeadline(time.Now().Add(timeout))
	if err := send(c, req); err != nil {
		return nil, err
	}
	return ipc.ReadResponse(bufio.NewReader(c))
}

func send(c net.Conn, req ipc.Request) error {
	b, _ := json.Marshal(req)
	_, err := c.Write(append(b, '\n'))
	return err
}

// Attach connects the current terminal to a session until detach or exit.
func Attach(id string) error {
	fd := int(os.Stdin.Fd())
	if !term.IsTerminal(fd) {
		return fmt.Errorf("attach needs a terminal")
	}
	cols, rows, _ := term.GetSize(fd)
	c, err := dial()
	if err != nil {
		return err
	}
	defer c.Close()
	if err := send(c, ipc.Request{Op: ipc.OpAttach, ID: id, Rows: uint16(rows), Cols: uint16(cols)}); err != nil {
		return err
	}
	br := bufio.NewReader(c)
	if _, err := ipc.ReadResponse(br); err != nil {
		return err
	}
	old, err := term.MakeRaw(fd)
	if err != nil {
		return err
	}
	defer func() { _ = term.Restore(fd, old) }()

	winch := make(chan os.Signal, 1)
	signal.Notify(winch, syscall.SIGWINCH)
	defer signal.Stop(winch)
	go func() {
		for range winch {
			if cl, r, err := term.GetSize(fd); err == nil {
				_ = ipc.WriteFrame(c, ipc.FrameResize, ipc.ResizePayload(uint16(r), uint16(cl)))
			}
		}
	}()

	detached := make(chan struct{})
	go func() {
		buf := make([]byte, 4096)
		for {
			n, err := os.Stdin.Read(buf)
			if err != nil {
				return
			}
			for i := 0; i < n; i++ {
				if buf[i] == DetachKey {
					if i > 0 {
						_ = ipc.WriteFrame(c, ipc.FrameData, buf[:i])
					}
					close(detached)
					return
				}
			}
			if err := ipc.WriteFrame(c, ipc.FrameData, buf[:n]); err != nil {
				return
			}
		}
	}()

	exited := make(chan string, 1)
	go func() {
		for {
			typ, p, err := ipc.ReadFrame(br)
			if err != nil {
				exited <- "connection closed"
				return
			}
			switch typ {
			case ipc.FrameData:
				_, _ = os.Stdout.Write(p)
			case ipc.FrameExit:
				exited <- "session exited"
				return
			}
		}
	}()

	select {
	case <-detached:
		fmt.Fprint(os.Stderr, "\r\n[detached]\r\n")
	case msg := <-exited:
		fmt.Fprintf(os.Stderr, "\r\n[%s]\r\n", msg)
	}
	return nil
}

// Stream sends req and returns the connection for the caller to read lines
// from after the OK response has been consumed.
func Stream(req ipc.Request) (net.Conn, error) {
	c, err := dial()
	if err != nil {
		return nil, fmt.Errorf("daemon not running: %w", err)
	}
	if err := send(c, req); err != nil {
		c.Close()
		return nil, err
	}
	br := bufio.NewReader(c)
	if _, err := ipc.ReadResponse(br); err != nil {
		c.Close()
		return nil, err
	}
	return &bufConn{Conn: c, r: br}, nil
}

type bufConn struct {
	net.Conn
	r *bufio.Reader
}

func (b *bufConn) Read(p []byte) (int, error) { return b.r.Read(p) }

// Command bc is the better-code CLI and daemon.
package main

import (
	"context"
	"encoding/json"
	"fmt"
	"io"
	"log/slog"
	"os"
	"os/signal"
	"path/filepath"
	"syscall"
	"text/tabwriter"
	"time"

	"golang.org/x/term"

	"github.com/tomasweigenast/better-code/internal/channel/telegram"
	"github.com/tomasweigenast/better-code/internal/client"
	"github.com/tomasweigenast/better-code/internal/daemon"
	"github.com/tomasweigenast/better-code/internal/hooks"
	"github.com/tomasweigenast/better-code/internal/ipc"
)

const usage = `bc — drive Claude Code sessions from anywhere

  bc run [dir] [-- cmd args...]   start a session (default: claude) and attach
  bc ls                           list sessions
  bc attach <id>                  attach this terminal (Ctrl-] detaches)
  bc send <id> <text>             paste text into a session and press Enter
  bc kill <id>                    kill a session
  bc events                       stream hook events (JSON lines)
  bc install-hooks [dir]          add bc hooks to <dir>/.claude/settings.local.json
  bc hook <Event>                 (internal) called by Claude hooks
  bc daemon                       run the daemon in the foreground
`

func main() {
	if len(os.Args) < 2 {
		fmt.Print(usage)
		os.Exit(2)
	}
	var err error
	switch os.Args[1] {
	case "daemon":
		err = runDaemon()
	case "run":
		err = runSession(os.Args[2:])
	case "ls":
		err = list()
	case "attach":
		err = need(2, func() error { return client.Attach(os.Args[2]) })
	case "send":
		err = need(3, func() error {
			_, e := client.Do(ipc.Request{Op: ipc.OpSend, ID: os.Args[2], Text: os.Args[3], Enter: true})
			return e
		})
	case "kill":
		err = need(2, func() error {
			_, e := client.Do(ipc.Request{Op: ipc.OpKill, ID: os.Args[2]})
			return e
		})
	case "hook":
		err = need(2, func() error { return runHook(os.Args[2]) })
	case "events":
		err = streamEvents()
	case "install-hooks":
		err = installHooks(os.Args[2:])
	case "-h", "--help", "help":
		fmt.Print(usage)
	default:
		fmt.Fprintf(os.Stderr, "unknown command %q\n\n%s", os.Args[1], usage)
		os.Exit(2)
	}
	if err != nil {
		fmt.Fprintln(os.Stderr, "bc:", err)
		os.Exit(1)
	}
}

func need(n int, f func() error) error {
	if len(os.Args) <= n {
		return fmt.Errorf("missing arguments\n\n%s", usage)
	}
	return f()
}

func runDaemon() error {
	log := slog.New(slog.NewTextHandler(os.Stderr, nil))
	ln, err := daemon.Listen(ipc.SocketPath())
	if err != nil {
		return err
	}
	defer os.Remove(ipc.SocketPath())
	sig := make(chan os.Signal, 1)
	signal.Notify(sig, syscall.SIGINT, syscall.SIGTERM)
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	go func() { <-sig; cancel(); _ = ln.Close() }()
	d := daemon.New(log)
	cfg, ok, err := telegram.LoadConfig()
	if err != nil {
		return err
	}
	if ok {
		log.Info("telegram enabled", "users", len(cfg.Users))
		go func() { _ = telegram.New(cfg, log).Run(ctx, d) }()
	}
	log.Info("daemon listening", "socket", ipc.SocketPath())
	return d.Serve(ln)
}

func runSession(args []string) error {
	dir := "."
	var command []string
	for i, a := range args {
		if a == "--" {
			command = args[i+1:]
			args = args[:i]
			break
		}
	}
	if len(args) > 0 {
		dir = args[0]
	}
	abs, err := filepath.Abs(dir)
	if err != nil {
		return err
	}
	if err := client.EnsureDaemon(); err != nil {
		return err
	}
	rows, cols := uint16(0), uint16(0)
	if c, r, err := term.GetSize(int(os.Stdout.Fd())); err == nil {
		rows, cols = uint16(r), uint16(c)
	}
	resp, err := client.Do(ipc.Request{Op: ipc.OpNew, Dir: abs, Command: command, Rows: rows, Cols: cols})
	if err != nil {
		return err
	}
	fmt.Fprintf(os.Stderr, "session %s (Ctrl-] to detach)\n", resp.ID)
	return client.Attach(resp.ID)
}

func list() error {
	resp, err := client.Do(ipc.Request{Op: ipc.OpLs})
	if err != nil {
		return err
	}
	w := tabwriter.NewWriter(os.Stdout, 0, 4, 2, ' ', 0)
	fmt.Fprintln(w, "ID\tSTATE\tAGE\tDIR")
	for _, s := range resp.Sessions {
		state := "running"
		if !s.Running {
			state = fmt.Sprintf("exited(%d)", s.Exit)
		}
		fmt.Fprintf(w, "%s\t%s\t%s\t%s\n", s.ID, state, time.Since(s.Started).Round(time.Second), s.Dir)
	}
	return w.Flush()
}

// runHook is invoked by Claude Code. It must never break the session: if the
// daemon is down or this is not a bc-managed session, it exits 0 silently.
func runHook(event string) error {
	id := os.Getenv("BC_SESSION_ID")
	if id == "" {
		return nil
	}
	payload, _ := io.ReadAll(os.Stdin)
	if !json.Valid(payload) {
		payload = nil
	}
	resp, err := client.Do(ipc.Request{Op: ipc.OpHook, ID: id, Event: event, Payload: payload})
	if err != nil || len(resp.Output) == 0 {
		return nil
	}
	_, err = os.Stdout.Write(resp.Output)
	return err
}

func streamEvents() error {
	c, err := client.Stream(ipc.Request{Op: ipc.OpEvents})
	if err != nil {
		return err
	}
	defer c.Close()
	_, err = io.Copy(os.Stdout, c)
	return err
}

func installHooks(args []string) error {
	dir := "."
	if len(args) > 0 {
		dir = args[0]
	}
	abs, err := filepath.Abs(dir)
	if err != nil {
		return err
	}
	exe, err := os.Executable()
	if err != nil {
		return err
	}
	path, err := hooks.Install(abs, exe)
	if err == nil {
		fmt.Println("hooks installed in", path)
	}
	return err
}

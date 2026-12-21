// Command bc is the better-code CLI and daemon.
package main

import (
	"context"
	"encoding/json"
	"errors"
	"flag"
	"fmt"
	"io"
	"log/slog"
	"os"
	"os/exec"
	"os/signal"
	"path/filepath"
	"strings"
	"syscall"
	"text/tabwriter"
	"time"

	"golang.org/x/term"
	"gopkg.in/yaml.v3"

	"github.com/tomasweigenast/better-code/internal/channel/telegram"
	"github.com/tomasweigenast/better-code/internal/client"
	"github.com/tomasweigenast/better-code/internal/configui"
	"github.com/tomasweigenast/better-code/internal/daemon"
	"github.com/tomasweigenast/better-code/internal/dashboard"
	"github.com/tomasweigenast/better-code/internal/globalcfg"
	"github.com/tomasweigenast/better-code/internal/hooks"
	"github.com/tomasweigenast/better-code/internal/ipc"
	"github.com/tomasweigenast/better-code/internal/prompts"
	"github.com/tomasweigenast/better-code/internal/workflow"
	"github.com/tomasweigenast/better-code/skills"
)

// version is set at release time with -ldflags "-X main.version=...".
var version = "dev"

const usage = `bc — drive Claude Code sessions from anywhere

  bc run [dir] [--name n] [-- cmd args...]   start a session (default: claude) and attach
  bc ls                           list sessions
  bc rename <id|name> [name]      name a session (no name clears it); names work wherever an id does
  bc attach <id|name>             attach this terminal (Ctrl-] detaches)
  bc send <id|name> <text>        paste text into a session and press Enter
  bc kill <id|name>               kill a session
  bc events                       stream hook events (JSON lines)
  bc delegate <role> [flags]      run a subagent (review|tests|explore|read|analyze|implement) and print its answer
  bc ask "<question>"             ask the user from an agent and print the answer (bc ask for help)
  bc note add|ls|get / bc result  short messages between agents (plan stages, checks; bc note for help)
  bc answer <id> <text> | bc questions   answer / list pending agent questions
  bc backends ls | test <name>    list / smoke-test delegate backends (~/.better-code/backends.yml)
  bc config [dir] [--show|--path|--list]   configure a project (interactive; stored in ~/.better-code)
  bc setup [--show|--defaults]    global settings: web dashboard on/off and port (alias: bc config --global)
  bc dashboard [--no-open]        open the local web dashboard (starts the daemon if needed)
  bc queue add|ls [-f file | text] [--dir d]   manage the project's prompt queue
  bc workflow start|approve|reject|status <id> [feedback]   drive the automatic workflow
  bc plan validate|submit|ls|status|logs|approve|reject|retry|cancel|switch|clean|step ...  multi-stage plans (bc plan for help)
  bc memory status|enable|search|add|propose|approve ...  per-project memory (engram): see bc memory
  bc agents ls | stop <id> | switch <id> --backend b   running checks/headless agents: stop one or hand its work to another
  bc suggested [dir|--global] [--dry-run] [--uninstall]   install recommended token-saving skills + hooks
  bc install-skills [dir|--global]  install the bc-* skills for Claude
  bc install-hooks [dir]          add bc hooks to <dir>/.claude/settings.local.json
  bc hook <Event>                 (internal) called by Claude hooks
  bc statusline                   (internal) status line of bc sessions (reports context and cost)
  bc resume <claude-session-id> [dir] [--name n]   resume a Claude conversation as a bc session
  bc daemon [stop|restart|status]  run the daemon in the foreground / stop, restart or show it
  bc version                      print the bc version
`

func main() {
	if len(os.Args) < 2 {
		fmt.Print(usage)
		os.Exit(2)
	}
	client.Version = version
	firstRun(os.Args[1])
	// Prompt overrides (prompts.yml) apply to every command: daemon, hooks, delegate.
	prompts.Use(filepath.Join(ipc.Home(), "prompts.yml"))
	var err error
	switch os.Args[1] {
	case "daemon":
		err = daemonCmd(os.Args[2:])
	case "resume":
		err = resume(os.Args[2:])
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
	case "rename":
		err = need(2, func() error {
			name := ""
			if len(os.Args) > 3 {
				name = os.Args[3]
			}
			_, e := client.Do(ipc.Request{Op: ipc.OpRename, ID: os.Args[2], Name: name})
			return e
		})
	case "kill":
		err = need(2, func() error {
			_, e := client.Do(ipc.Request{Op: ipc.OpKill, ID: os.Args[2]})
			return e
		})
	case "hook":
		err = need(2, func() error { return runHook(os.Args[2]) })
	case "statusline":
		err = statusLine(os.Stdin, os.Stdout)
	case "events":
		err = streamEvents()
	case "delegate":
		err = delegate(os.Args[2:])
	case "agents":
		err = agentsCmd(os.Args[2:])
	case "backends":
		err = backendsCmd(os.Args[2:])
	case "config":
		err = configCmd(os.Args[2:])
	case "setup":
		err = setupCmd(os.Args[2:])
	case "dashboard":
		err = dashboardCmd(os.Args[2:])
	case "queue":
		err = queueCmd(os.Args[2:])
	case "workflow":
		err = workflowCmd(os.Args[2:])
	case "ask":
		err = askCmd(os.Args[2:])
	case "answer":
		err = answerCmd(os.Args[2:])
	case "questions":
		err = questionsCmd()
	case "note":
		err = noteCmd(os.Args[2:])
	case "result":
		err = resultCmd(os.Args[2:])
	case "plan":
		err = planCmd(os.Args[2:])
	case "memory":
		err = memoryCmd(os.Args[2:])
	case "suggested":
		err = suggestedCmd(os.Args[2:])
	case "install-skills":
		err = installSkills(os.Args[2:])
	case "install-hooks":
		err = installHooks(os.Args[2:])
	case "version", "--version", "-v":
		fmt.Println(version)
	case "-h", "--help", "help":
		fmt.Print(usage)
	default:
		fmt.Fprintf(os.Stderr, "unknown command %q\n\n%s", os.Args[1], usage)
		os.Exit(2)
	}
	if errors.Is(err, errNoAnswerYet) {
		os.Exit(3)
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

func daemonCmd(args []string) error {
	if len(args) == 0 {
		return runDaemon()
	}
	switch args[0] {
	case "stop":
		return client.StopDaemon()
	case "restart":
		if err := client.StopDaemon(); err != nil {
			return err
		}
		if err := client.EnsureDaemon(); err != nil {
			return err
		}
		fmt.Println("daemon restarted")
		return nil
	case "status":
		resp, err := client.Do(ipc.Request{Op: ipc.OpVersion})
		if err != nil {
			fmt.Println("daemon not running")
			return nil
		}
		v := resp.Version
		if v == "" {
			v = "unknown (older than this command)"
		}
		fmt.Printf("daemon running, version %s, %d sessions (this bc: %s)\n", v, len(resp.Sessions), version)
		return nil
	}
	return fmt.Errorf("usage: bc daemon [stop|restart|status]")
}

// resume starts a bc session that resumes a Claude conversation:
// shorthand for bc run [dir] [--name n] -- claude --resume <id>.
func resume(args []string) error {
	const u = "usage: bc resume <claude-session-id> [dir] [--name n]"
	var id string
	var rest []string
	for i := 0; i < len(args); i++ {
		a := args[i]
		switch {
		case a == "--name" || a == "-n":
			if i+1 >= len(args) {
				return fmt.Errorf(u)
			}
			rest = append(rest, a, args[i+1])
			i++
		case strings.HasPrefix(a, "-"):
			if a == "-h" || a == "--help" {
				fmt.Println(u)
				return nil
			}
			rest = append(rest, a)
		case id == "":
			id = a
		default:
			rest = append(rest, a)
		}
	}
	if id == "" {
		return fmt.Errorf(u)
	}
	return runSession(append(rest, "--", "claude", "--resume", id))
}

func runDaemon() error {
	daemon.Version = version
	log := slog.New(slog.NewTextHandler(os.Stderr, nil))
	ln, err := daemon.Listen(ipc.SocketPath())
	if err != nil {
		return err
	}
	defer os.Remove(ipc.SocketPath())
	agentPath()
	sig := make(chan os.Signal, 1)
	signal.Notify(sig, syscall.SIGINT, syscall.SIGTERM)
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	d := daemon.New(log)
	// Sessions die with the daemon (their PTYs close); Shutdown keeps them in
	// sessions.json so the next daemon resumes them.
	go func() { <-sig; d.Shutdown(); cancel(); _ = ln.Close() }()
	cfg, ok, err := telegram.LoadConfig()
	if err != nil {
		return err
	}
	if ok {
		log.Info("telegram enabled", "users", len(cfg.Users))
		go func() { _ = telegram.New(cfg, log).Run(ctx, d) }()
	}
	gcfg, err := globalcfg.Load()
	if err != nil {
		log.Warn("global config", "err", err)
	} else if gcfg.Dashboard.Enabled {
		go func() {
			if err := dashboard.New(d, gcfg.Dashboard, log).Run(ctx); err != nil {
				log.Error("dashboard disabled", "err", err)
			}
		}()
	}
	go d.Run(ctx)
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
	const runUsage = "usage: bc run [dir] [--name n] [-- command...]"
	name := ""
	for i := 0; i < len(args); i++ {
		a := args[i]
		switch {
		case a == "--name" || a == "-n":
			if i+1 >= len(args) {
				return fmt.Errorf("%s needs a value (%s)", a, runUsage)
			}
			name = args[i+1]
			args = append(args[:i:i], args[i+2:]...)
			i--
		case strings.HasPrefix(a, "--name="):
			name = strings.TrimPrefix(a, "--name=")
			args = append(args[:i:i], args[i+1:]...)
			i--
		}
	}
	if len(args) > 1 {
		return fmt.Errorf(runUsage)
	}
	if len(args) == 1 {
		switch a := args[0]; {
		case a == "-h" || a == "--help":
			fmt.Print(usage)
			return nil
		case strings.HasPrefix(a, "-"):
			return fmt.Errorf("unknown flag %q (%s)", a, runUsage)
		}
		dir = args[0]
	}
	abs, err := filepath.Abs(dir)
	if err != nil {
		return err
	}
	if fi, err := os.Stat(abs); err != nil || !fi.IsDir() {
		return fmt.Errorf("%s is not a directory", abs)
	}
	ensureConfig(abs)
	updateSkills(abs)
	if err := client.EnsureDaemon(); err != nil {
		return err
	}
	rows, cols := uint16(0), uint16(0)
	if c, r, err := term.GetSize(int(os.Stdout.Fd())); err == nil {
		rows, cols = uint16(r), uint16(c)
	}
	resp, err := client.Do(ipc.Request{Op: ipc.OpNew, Dir: abs, Name: name, Command: command, Rows: rows, Cols: cols})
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
	fmt.Fprintln(w, "ID\tNAME\tSTATE\tAGE\tDIR")
	for _, s := range resp.Sessions {
		state := "running"
		if !s.Running {
			state = fmt.Sprintf("exited(%d)", s.Exit)
		} else if s.Resumed {
			state = "running(resumed)"
		}
		name := s.Name
		if name == "" {
			name = "-"
		}
		fmt.Fprintf(w, "%s\t%s\t%s\t%s\t%s\n", s.ID, name, state, time.Since(s.Started).Round(time.Second), s.Dir)
	}
	return w.Flush()
}

// runHook is invoked by Claude Code. It must never break the session: if the
// daemon is down or this is not a bc-managed session, it exits 0 silently.
func runHook(event string) error {
	id := os.Getenv("BC_SESSION_ID")
	if event == "PreToolUse" {
		// Deterministic and local: must not depend on the daemon being up.
		payload, _ := io.ReadAll(io.LimitReader(os.Stdin, 1<<20))
		out := preToolUse(id, payload)
		if out == "" && id != "" && json.Valid(payload) {
			// Live activity only: best-effort, never slows the tool down much.
			_, _ = client.DoTimeout(ipc.Request{Op: ipc.OpHook, ID: id, Event: event, Payload: payload}, liveTimeout)
		}
		_, err := io.WriteString(os.Stdout, out)
		return err
	}
	if id == "" {
		return nil
	}
	if event == "PostToolUse" {
		// The tool's response can be huge and live state does not need it.
		var p struct {
			ToolName       string `json:"tool_name"`
			TranscriptPath string `json:"transcript_path"`
			Cwd            string `json:"cwd"`
		}
		_ = json.NewDecoder(os.Stdin).Decode(&p)
		payload, _ := json.Marshal(p)
		_, _ = client.DoTimeout(ipc.Request{Op: ipc.OpHook, ID: id, Event: event, Payload: payload}, liveTimeout)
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

// preToolUse returns the hook decision for a tool call ("" lets it through).
func preToolUse(id string, payload []byte) string {
	var c struct {
		ToolName string `json:"tool_name"`
		Cwd      string `json:"cwd"`
	}
	_ = json.Unmarshal(payload, &c)
	switch c.ToolName {
	case "", hooks.SubagentTool:
		// Native subagents are denied only in bc-managed sessions.
		if id != "" && os.Getenv("BC_ALLOW_NATIVE_AGENTS") == "" {
			return hooks.DenyNativeAgent()
		}
	case hooks.AskTool:
		if id != "" && os.Getenv("BC_ALLOW_ASK_USER_QUESTION") == "" {
			return hooks.DenyAsk()
		}
	case "Write", "Edit":
		if id == "" || os.Getenv("BC_ALLOW_HOME_WRITES") != "" {
			return ""
		}
		return hooks.WriteGuard(payload, ipc.Home())
	case "Read", "Bash":
		if os.Getenv("BC_ALLOW_BIG_READS") != "" || os.Getenv("BC_DELEGATED") != "" {
			return ""
		}
		root := os.Getenv("CLAUDE_PROJECT_DIR")
		if root == "" {
			root = c.Cwd
		}
		cfg, err := store().Load(root)
		if err != nil || !cfg.ReadGuard.Enabled {
			return ""
		}
		return hooks.ReadGuard(payload, cfg.ReadGuard.MinLines)
	}
	return ""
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

// agentPath puts this bc first in PATH for every agent the daemon starts, so
// `bc ask` reaches this daemon (not macOS's /usr/bin/bc calculator or an
// older bc elsewhere in PATH).
func agentPath() {
	exe, err := os.Executable()
	if err != nil {
		return
	}
	if r, err := filepath.EvalSymlinks(exe); err == nil {
		exe = r
	}
	if filepath.Base(exe) != "bc" {
		return // e.g. a test binary: nothing named bc to put first
	}
	os.Setenv("PATH", filepath.Dir(exe)+string(os.PathListSeparator)+os.Getenv("PATH"))
}

// updateSkills refreshes the bc skills installed in the project and globally
// that are copies of an older bc version (never edited), so upgrading bc also
// upgrades them. Edited skills are left alone.
func updateSkills(project string) {
	roots := []string{filepath.Join(project, ".claude", "skills")}
	if out, err := exec.Command("git", "-C", project, "rev-parse", "--show-toplevel").Output(); err == nil {
		if top := strings.TrimSpace(string(out)); top != "" && top != project {
			roots = append(roots, filepath.Join(top, ".claude", "skills"))
		}
	}
	if h, err := os.UserHomeDir(); err == nil {
		roots = append(roots, filepath.Join(h, ".claude", "skills"))
	}
	for _, r := range roots {
		if up, err := skills.Update(r); err != nil {
			fmt.Fprintf(os.Stderr, "bc: actualizando skills en %s: %v\n", r, err)
		} else if len(up) > 0 {
			fmt.Fprintf(os.Stderr, "bc: skills de bc actualizadas o agregadas (%s) en %s\n", strings.Join(up, ", "), r)
		}
	}
}

func installSkills(args []string) error {
	root := ""
	if len(args) > 0 && args[0] == "--global" {
		h, err := os.UserHomeDir()
		if err != nil {
			return err
		}
		root = filepath.Join(h, ".claude", "skills")
	} else {
		dir := "."
		if len(args) > 0 {
			dir = args[0]
		}
		abs, err := filepath.Abs(dir)
		if err != nil {
			return err
		}
		root = filepath.Join(abs, ".claude", "skills")
	}
	names, err := skills.Install(root)
	if err == nil {
		fmt.Println("installed", strings.Join(names, ", "), "in", root)
	}
	return err
}

// queueCmd manages the queue files directly: no daemon is needed.
func queueCmd(args []string) error {
	if len(args) == 0 {
		return fmt.Errorf("usage: bc queue add|ls [-f file | text...] [--dir d]")
	}
	sub := args[0]
	fs := flag.NewFlagSet("queue", flag.ContinueOnError)
	file := fs.String("f", "", "read the prompt from a file")
	dir := fs.String("dir", ".", "project directory")
	if err := fs.Parse(args[1:]); err != nil {
		return err
	}
	abs, err := filepath.Abs(*dir)
	if err != nil {
		return err
	}
	q := store().Queue(abs)
	switch sub {
	case "add":
		text := strings.Join(fs.Args(), " ")
		if *file != "" {
			b, err := os.ReadFile(*file)
			if err != nil {
				return err
			}
			text = string(b)
		} else if text == "" && !term.IsTerminal(int(os.Stdin.Fd())) {
			b, _ := io.ReadAll(os.Stdin)
			text = string(b)
		}
		name, err := q.Add(text)
		if err == nil {
			fmt.Println("queued", name)
		}
		return err
	case "ls":
		names, err := q.List()
		for _, n := range names {
			fmt.Println(n)
		}
		return err
	}
	return fmt.Errorf("unknown queue command %q (add, ls)", sub)
}

func workflowCmd(args []string) error {
	if len(args) < 2 {
		return fmt.Errorf("usage: bc workflow start|approve|reject|status <id> [feedback]")
	}
	switch args[0] {
	case "start", "approve", "reject", "status":
	default:
		return fmt.Errorf("unknown workflow command %q", args[0])
	}
	if args[0] == "start" {
		if ls, err := client.Do(ipc.Request{Op: ipc.OpLs}); err == nil {
			for _, si := range ls.Sessions {
				if si.ID == args[1] {
					ensureConfig(si.Dir)
				}
			}
		}
	}
	resp, err := client.Do(ipc.Request{Op: ipc.OpWorkflow, Action: args[0], ID: args[1], Text: strings.Join(args[2:], " ")})
	if err != nil {
		return err
	}
	if resp.Message != "" {
		fmt.Println(resp.Message)
	}
	return nil
}

func store() workflow.Store { return workflow.Store{Home: ipc.Home()} }

// ensureConfig runs the wizard the first time a project is used from a
// terminal. Without a terminal (or if cancelled) nothing is saved and the
// defaults apply.
func ensureConfig(dir string) {
	if store().Exists(dir) || !configui.Interactive() {
		return
	}
	fmt.Fprintf(os.Stderr, "Primera vez en %s: configuremos el workflow (se puede cambiar con `bc config`).\n\n", dir)
	if err := editConfig(dir); err != nil {
		fmt.Fprintln(os.Stderr, "bc: config:", err)
	}
}

func editConfig(dir string) error {
	st := store()
	cur, err := st.Load(dir)
	if err != nil {
		return err
	}
	cfg, saved, err := configui.Run(os.Stdin, os.Stderr, cur)
	if err != nil || !saved {
		return err
	}
	if err := st.Save(dir, cfg); err != nil {
		return err
	}
	fmt.Fprintln(os.Stderr, "guardado en", st.ConfigPath(dir))
	return nil
}

func configCmd(args []string) error {
	fs := flag.NewFlagSet("config", flag.ContinueOnError)
	show := fs.Bool("show", false, "print the stored config")
	path := fs.Bool("path", false, "print the config file path")
	list := fs.Bool("list", false, "list configured projects")
	global := fs.Bool("global", false, "edit the global settings (same as bc setup)")
	if err := fs.Parse(args); err != nil {
		return err
	}
	if *global {
		var rest []string
		if *show {
			rest = append(rest, "--show")
		}
		return setupCmd(rest)
	}
	st := store()
	if *list {
		ps, err := st.Projects()
		for _, p := range ps {
			fmt.Println(p)
		}
		return err
	}
	dir := "."
	if fs.NArg() > 0 {
		dir = fs.Arg(0)
	}
	abs, err := filepath.Abs(dir)
	if err != nil {
		return err
	}
	switch {
	case *path:
		fmt.Println(st.ConfigPath(abs))
		return nil
	case *show:
		cfg, err := st.Load(abs)
		if err != nil {
			return err
		}
		b, err := yaml.Marshal(cfg)
		if err == nil {
			fmt.Print(string(b))
		}
		return err
	}
	if !configui.Interactive() {
		return fmt.Errorf("bc config needs a terminal (use --show or --path)")
	}
	return editConfig(abs)
}

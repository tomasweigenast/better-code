package main

import (
	"encoding/json"
	"flag"
	"fmt"
	"io"
	"os"
	"os/signal"
	"path/filepath"
	"strings"
	"time"

	"github.com/tomasweigenast/better-code/internal/client"
	"github.com/tomasweigenast/better-code/internal/ipc"
	"github.com/tomasweigenast/better-code/internal/plan"
)

const planUsage = `usage:
  bc plan new <name> [--dir d] < plan.yml        store plan.yml (stdin or --file f) in the plan's sources dir and validate it
  bc plan put <name> <file> [--dir d] < content  store a source file (stage prompt, README.md)
  bc plan show <name> [file] [--dir d]           print plan.yml (or a source file); no file + -l lists them
  bc plan path <name> [--dir d]                  print the plan's sources dir
  bc plan validate <name|plan.yml> [--dir d]     check a plan and print its waves
  bc plan submit <name|plan.yml> [--dir d] [--session id] [--start]
                                                  send it to the daemon (--session: who merges at the end;
                                                  default $BC_SESSION_ID)
  bc plan ls                                      list plans
  bc plan start|status|clean <plan>
  bc plan cancel <plan> [stage]                   cancel the plan, or only one stage (retry runs it again)
  bc plan switch <plan> <stage> [--backend b] [--model m] [--effort e] [--executor session|headless]
                                                  change a stage's agent: a stopped stage is retried with it,
                                                  a running one hands its work over to it
  bc plan rm <plan>                               delete a finished/stopped plan from the history (branches stay)
  bc plan approve <plan> <stage>
  bc plan reject <plan> <stage> [feedback...]
  bc plan answer <plan> <stage> <text...>         answer a stage's pending question (merge conflicts)
  bc plan retry <plan> <stage>
  bc plan logs <plan> <stage> [-f]                stage output (-f follows it live)
  bc plan step <plan> <step> done|failed|skipped [--note text]
                                                  report a finish step (merge, tests, push, pr, clean);
                                                  merge done is checked in git; pr: --note <url>
  bc plan handoff <plan> [--session id]           (re)send the finish steps to a session (default: main, or a new one; "new" opens one)`

func planCmd(args []string) error {
	if len(args) == 0 {
		return fmt.Errorf("%s", planUsage)
	}
	sub, rest := args[0], args[1:]
	switch sub {
	case "validate", "submit":
		return planFile(sub, rest)
	case "new", "path":
		return planSrc(sub, rest)
	case "put", "show":
		return planSrcFile(sub, rest)
	case "ls":
		return planOp(ipc.Request{Action: "ls"})
	case "cancel":
		if len(rest) < 1 || len(rest) > 2 {
			return fmt.Errorf("usage: bc plan cancel <plan> [stage]")
		}
		req := ipc.Request{Action: sub, ID: rest[0]}
		if len(rest) == 2 {
			req.Stage = rest[1]
		}
		return planOp(req)
	case "switch":
		req, err := planSwitchRequest(rest)
		if err != nil {
			return err
		}
		return planOp(req)
	case "start", "status", "clean", "rm":
		if sub == "rm" {
			sub = "delete"
		}
		if len(rest) != 1 {
			return fmt.Errorf("usage: bc plan %s <plan>", sub)
		}
		return planOp(ipc.Request{Action: sub, ID: rest[0]})
	case "approve", "retry":
		if len(rest) != 2 {
			return fmt.Errorf("usage: bc plan %s <plan> <stage>", sub)
		}
		return planOp(ipc.Request{Action: sub, ID: rest[0], Stage: rest[1]})
	case "reject":
		if len(rest) < 2 {
			return fmt.Errorf("usage: bc plan reject <plan> <stage> [feedback...]")
		}
		return planOp(ipc.Request{Action: sub, ID: rest[0], Stage: rest[1], Text: strings.Join(rest[2:], " ")})
	case "answer":
		if len(rest) < 3 {
			return fmt.Errorf("usage: bc plan answer <plan> <stage> <text...>")
		}
		return planOp(ipc.Request{Action: sub, ID: rest[0], Stage: rest[1], Text: strings.Join(rest[2:], " ")})
	case "logs":
		return planLogs(rest)
	case "step":
		req, err := planStepRequest(rest)
		if err != nil {
			return err
		}
		return planOp(req)
	case "handoff":
		fs := flag.NewFlagSet("handoff", flag.ContinueOnError)
		session := fs.String("session", "", "session that gets the finish steps (default: the plan's main session)")
		if len(rest) == 0 || strings.HasPrefix(rest[0], "-") {
			return fmt.Errorf("usage: bc plan handoff <plan> [--session id]")
		}
		if err := fs.Parse(rest[1:]); err != nil {
			return err
		}
		return planOp(ipc.Request{Action: "handoff", ID: rest[0], Name: *session})
	}
	return fmt.Errorf("unknown plan command %q\n\n%s", sub, planUsage)
}

// planSwitchRequest parses `bc plan switch <plan> <stage> [flags]`.
func planSwitchRequest(args []string) (ipc.Request, error) {
	usage := fmt.Errorf("usage: bc plan switch <plan> <stage> [--backend b] [--model m] [--effort e] [--executor session|headless]")
	if len(args) < 2 || strings.HasPrefix(args[0], "-") || strings.HasPrefix(args[1], "-") {
		return ipc.Request{}, usage
	}
	fs := flag.NewFlagSet("switch", flag.ContinueOnError)
	var ed plan.StageEdit
	str := func(name, help string, dst **string) {
		fs.Func(name, help, func(v string) error { *dst = &v; return nil })
	}
	str("backend", "backend of the stage's agent (headless stages)", &ed.Backend)
	str("model", "model", &ed.Model)
	str("effort", "effort", &ed.Effort)
	str("executor", "session or headless", &ed.Executor)
	if err := fs.Parse(args[2:]); err != nil {
		return ipc.Request{}, err
	}
	if ed.Backend == nil && ed.Model == nil && ed.Effort == nil && ed.Executor == nil {
		return ipc.Request{}, usage
	}
	b, _ := json.Marshal(ed)
	return ipc.Request{Action: "switch", ID: args[0], Stage: args[1], Payload: b}, nil
}

// StepReport is the payload of the plan "step" action.
type StepReport struct {
	Status string `json:"status"`
	Note   string `json:"note,omitempty"`
}

// planStepRequest parses `bc plan step <plan> <step> <status> [--note text]`.
func planStepRequest(args []string) (ipc.Request, error) {
	usage := fmt.Errorf("usage: bc plan step <plan> <step> done|failed|skipped [--note text]")
	if len(args) < 3 {
		return ipc.Request{}, usage
	}
	fs := flag.NewFlagSet("step", flag.ContinueOnError)
	note := fs.String("note", "", "summary, failure reason or PR url")
	if err := fs.Parse(args[3:]); err != nil {
		return ipc.Request{}, err
	}
	switch args[2] {
	case plan.StepDone, plan.StepFailed, plan.StepSkipped:
	default:
		return ipc.Request{}, usage
	}
	note2 := strings.TrimSpace(strings.Join(append([]string{*note}, fs.Args()...), " "))
	b, _ := json.Marshal(StepReport{Status: args[2], Note: note2})
	return ipc.Request{Action: "step", ID: args[0], Stage: args[1], Payload: b}, nil
}

func planOp(req ipc.Request) error {
	req.Op = ipc.OpPlan
	resp, err := client.Do(req)
	if err != nil {
		return err
	}
	if resp.Message != "" {
		fmt.Println(resp.Message)
	}
	return nil
}

func planFile(sub string, args []string) error {
	if len(args) == 0 || strings.HasPrefix(args[0], "-") {
		return fmt.Errorf("usage: bc plan %s <plan.yml> [flags]", sub)
	}
	arg := args[0]
	fs := flag.NewFlagSet("plan", flag.ContinueOnError)
	dir := fs.String("dir", ".", "project directory")
	session := fs.String("session", os.Getenv("BC_SESSION_ID"), "main session that merges at the end")
	start := fs.Bool("start", false, "start right away")
	if err := fs.Parse(args[1:]); err != nil {
		return err
	}
	abs, err := filepath.Abs(*dir)
	if err != nil {
		return err
	}
	p, err := plan.Load(resolvePlanArg(arg, abs))
	if err != nil {
		return err
	}
	if _, err := plan.RevParse(abs, p.Base); err != nil {
		return fmt.Errorf("base: %w", err)
	}
	reg, err := registry(abs)
	if err != nil {
		return err
	}
	for _, s := range p.Stages {
		r := p.Resolve(s)
		if r.Executor == plan.ExecHeadless || r.Kind == plan.KindCheckpoint {
			if _, err := reg.Get(r.Backend); err != nil {
				return fmt.Errorf("stage %s: %w", s.ID, err)
			}
		}
	}
	if sub == "validate" {
		fmt.Print(p.Table())
		return nil
	}
	if err := client.EnsureDaemon(); err != nil {
		return err
	}
	b, err := json.Marshal(p)
	if err != nil {
		return err
	}
	resp, err := client.Do(ipc.Request{Op: ipc.OpPlan, Action: "submit", Dir: abs, ID: *session, Enter: *start, Payload: b})
	if err != nil {
		return err
	}
	id := resp.Message
	fmt.Printf("plan %s enviado\n", id)
	if *start {
		fmt.Printf("en curso: bc plan status %s\n", id)
	} else {
		fmt.Printf("arrancalo con: bc plan start %s\n", id)
	}
	if *session == "" {
		fmt.Println("sin sesión principal: al terminar, bc abre una sesión para los pasos finales (handoff_model en config.yml)")
	}
	return nil
}

// resolvePlanArg maps a plan name to its sources' plan.yml. An existing file or
// anything that is not a valid id is taken as a path.
func resolvePlanArg(arg, project string) string {
	if _, err := os.Stat(arg); err == nil || !plan.ValidID(arg) {
		return arg
	}
	return filepath.Join(plan.SourceDir(store(), project, arg), "plan.yml")
}

// planSrc implements `bc plan new|path <name>`.
func planSrc(sub string, args []string) error {
	if len(args) == 0 || strings.HasPrefix(args[0], "-") {
		return fmt.Errorf("usage: bc plan %s <name> [--dir d]", sub)
	}
	name := args[0]
	fs := flag.NewFlagSet("plan", flag.ContinueOnError)
	dir := fs.String("dir", ".", "project directory")
	file := fs.String("file", "", "plan.yml to store (default stdin)")
	if err := fs.Parse(args[1:]); err != nil {
		return err
	}
	if !plan.ValidID(name) {
		return fmt.Errorf("invalid plan name %q", name)
	}
	abs, err := filepath.Abs(*dir)
	if err != nil {
		return err
	}
	src := plan.SourceDir(store(), abs, name)
	if sub != "new" {
		fmt.Println(src)
		return nil
	}
	if err := os.MkdirAll(src, 0o700); err != nil {
		return err
	}
	data, err := readInput(*file)
	if err != nil {
		return err
	}
	if data == nil {
		fmt.Fprintln(os.Stderr, "bc: deprecated: pass plan.yml on stdin (bc plan new <name> < plan.yml) instead of writing into the dir")
		fmt.Println(src)
		return nil
	}
	if err := os.WriteFile(filepath.Join(src, "plan.yml"), data, 0o600); err != nil {
		return err
	}
	fmt.Println("plan.yml guardado en", src)
	return nil
}

// readInput reads file (or stdin when it is not a terminal); nil when there is no input.
func readInput(file string) ([]byte, error) {
	if file != "" {
		return os.ReadFile(file)
	}
	if fi, err := os.Stdin.Stat(); err != nil || fi.Mode()&os.ModeCharDevice != 0 {
		return nil, nil
	}
	data, err := io.ReadAll(os.Stdin)
	if len(data) == 0 {
		return nil, err
	}
	return data, err
}

// planSrcFile implements `bc plan put|show <name> [file]`.
func planSrcFile(sub string, args []string) error {
	var pos []string
	fs := flag.NewFlagSet("plan", flag.ContinueOnError)
	dir := fs.String("dir", ".", "project directory")
	list := fs.Bool("l", false, "list the source files")
	for len(args) > 0 {
		if err := fs.Parse(args); err != nil {
			return err
		}
		if fs.NArg() == 0 {
			break
		}
		pos = append(pos, fs.Arg(0))
		args = fs.Args()[1:]
	}
	if len(pos) == 0 || len(pos) > 2 || (sub == "put" && len(pos) != 2) {
		return fmt.Errorf("%s", planUsage)
	}
	if !plan.ValidID(pos[0]) {
		return fmt.Errorf("invalid plan name %q", pos[0])
	}
	abs, err := filepath.Abs(*dir)
	if err != nil {
		return err
	}
	src := plan.SourceDir(store(), abs, pos[0])
	if sub == "show" && *list {
		es, err := os.ReadDir(src)
		if err != nil {
			return err
		}
		for _, e := range es {
			fmt.Println(e.Name())
		}
		return nil
	}
	name := "plan.yml"
	if len(pos) == 2 {
		name = pos[1]
	}
	if name != filepath.Base(name) || strings.HasPrefix(name, ".") {
		return fmt.Errorf("invalid file name %q (no dirs)", name)
	}
	if sub == "show" {
		data, err := os.ReadFile(filepath.Join(src, name))
		if err != nil {
			return err
		}
		_, err = os.Stdout.Write(data)
		return err
	}
	data, err := readInput("")
	if err != nil {
		return err
	}
	if data == nil {
		return fmt.Errorf("bc plan put: pass the content on stdin")
	}
	if err := os.MkdirAll(src, 0o700); err != nil {
		return err
	}
	return os.WriteFile(filepath.Join(src, name), data, 0o600)
}

func planLogs(args []string) error {
	fs := flag.NewFlagSet("logs", flag.ContinueOnError)
	follow := fs.Bool("f", false, "follow")
	var pos []string
	for len(args) > 0 {
		if err := fs.Parse(args); err != nil {
			return err
		}
		if fs.NArg() == 0 {
			break
		}
		pos = append(pos, fs.Arg(0))
		args = fs.Args()[1:]
	}
	if len(pos) != 2 {
		return fmt.Errorf("usage: bc plan logs <plan> <stage> [-f]")
	}
	resp, err := client.Do(ipc.Request{Op: ipc.OpPlan, Action: "log", ID: pos[0], Stage: pos[1]})
	if err != nil {
		return err
	}
	f, err := os.Open(resp.Message)
	if os.IsNotExist(err) && *follow {
		for os.IsNotExist(err) {
			time.Sleep(500 * time.Millisecond)
			f, err = os.Open(resp.Message)
		}
	}
	if os.IsNotExist(err) {
		return fmt.Errorf("la etapa %s todavía no tiene salida", pos[1])
	}
	if err != nil {
		return err
	}
	defer f.Close()
	if _, err := io.Copy(os.Stdout, f); err != nil || !*follow {
		return err
	}
	sig := make(chan os.Signal, 1)
	signal.Notify(sig, os.Interrupt)
	tick := time.NewTicker(300 * time.Millisecond)
	defer tick.Stop()
	for {
		select {
		case <-sig:
			return nil
		case <-tick.C:
			if _, err := io.Copy(os.Stdout, f); err != nil {
				return err
			}
		}
	}
}

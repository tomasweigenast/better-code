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
  bc plan new <name> [--dir d]                   create the plan's sources dir (~/.better-code, outside the repo) and print it
  bc plan path <name> [--dir d]                  print the plan's sources dir
  bc plan validate <name|plan.yml> [--dir d]     check a plan and print its waves
  bc plan submit <name|plan.yml> [--dir d] [--session id] [--start]
                                                  send it to the daemon (--session: who merges at the end;
                                                  default $BC_SESSION_ID)
  bc plan ls                                      list plans
  bc plan start|status|cancel|clean <plan>
  bc plan rm <plan>                               delete a finished/stopped plan from the history (branches stay)
  bc plan approve <plan> <stage>
  bc plan reject <plan> <stage> [feedback...]
  bc plan answer <plan> <stage> <text...>         answer a stage's pending question (merge conflicts)
  bc plan retry <plan> <stage>
  bc plan logs <plan> <stage> [-f]                stage output (-f follows it live)`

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
	case "ls":
		return planOp(ipc.Request{Action: "ls"})
	case "start", "status", "cancel", "clean", "rm":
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
	}
	return fmt.Errorf("unknown plan command %q\n\n%s", sub, planUsage)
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
		fmt.Println("sin sesión principal: al terminar se notifica el pedido de merge en vez de enviarlo")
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
	if sub == "new" {
		if err := os.MkdirAll(src, 0o700); err != nil {
			return err
		}
	}
	fmt.Println(src)
	return nil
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

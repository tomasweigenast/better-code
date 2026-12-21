package main

import (
	"context"
	"flag"
	"fmt"
	"io"
	"os"
	"path/filepath"
	"sort"
	"strings"
	"time"

	"golang.org/x/term"

	"github.com/tomasweigenast/better-code/internal/agent"
	"github.com/tomasweigenast/better-code/internal/delegation"
	"github.com/tomasweigenast/better-code/internal/globalcfg"
)

type multiFlag []string

func (m *multiFlag) String() string     { return strings.Join(*m, ",") }
func (m *multiFlag) Set(v string) error { *m = append(*m, v); return nil }

func roleNames() string {
	var names []string
	for n, r := range agent.Roles {
		if r.Internal {
			continue
		}
		names = append(names, n)
	}
	sort.Strings(names)
	return strings.Join(names, ", ")
}

// registry loads ~/.better-code/backends.yml plus the project's backends.yml.
func registry(project string) (*agent.Registry, error) {
	st := store()
	return agent.LoadRegistry(filepath.Join(st.Home, "backends.yml"), filepath.Join(st.ProjectDir(project), "backends.yml"))
}

func delegate(args []string) error {
	if len(args) == 0 || strings.HasPrefix(args[0], "-") {
		return fmt.Errorf("usage: bc delegate <role> [--brief text | -f file] [--path p]... [--model m] [--effort e] [--backend b] [--dir d] [--timeout 20m]\nroles: %s", roleNames())
	}
	if os.Getenv("BC_DELEGATED") != "" {
		return fmt.Errorf("delegated agents cannot delegate further")
	}
	roleName := args[0]
	fs := flag.NewFlagSet("delegate", flag.ContinueOnError)
	brief := fs.String("brief", "", "brief text")
	file := fs.String("f", "", "read brief from file")
	model := fs.String("model", "", "model override")
	effort := fs.String("effort", "", "effort override")
	backend := fs.String("backend", "claude", "backend (see bc backends ls)")
	dir := fs.String("dir", ".", "working directory")
	timeout := fs.Duration("timeout", 20*time.Minute, "timeout")
	var paths multiFlag
	fs.Var(&paths, "path", "file to attach (read role; repeatable)")
	if err := fs.Parse(args[1:]); err != nil {
		return err
	}
	role, ok := agent.Roles[roleName]
	if !ok || role.Internal {
		return fmt.Errorf("unknown role %q (%s)", roleName, roleNames())
	}
	text := *brief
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
	if strings.TrimSpace(text) == "" {
		return fmt.Errorf("empty brief: use --brief, -f or stdin")
	}
	abs, err := filepath.Abs(*dir)
	if err != nil {
		return err
	}
	if len(paths) > 0 {
		if text, err = agent.WithFiles(text, abs, paths); err != nil {
			return err
		}
	} else if roleName == "read" {
		return fmt.Errorf("the read role needs --path (use analyze when the files are unknown)")
	}
	reg, err := registry(abs)
	if err != nil {
		return err
	}
	be, err := reg.Get(*backend)
	if err != nil {
		return err
	}
	runDir := abs
	if roleName == "analyze" {
		snap, cleanup, err := agent.Snapshot(abs)
		if err != nil {
			return err
		}
		defer cleanup()
		runDir = snap
	}
	ctx, cancel := context.WithTimeout(context.Background(), *timeout)
	defer cancel()
	rep := newDelegateReporter(delegation.Info{Role: roleName, Backend: *backend, Model: *model, Effort: *effort,
		Brief: text, Dir: abs, Parent: os.Getenv("BC_SESSION_ID")})
	// Nobody can be asked to pick another agent here: a stalled agent's
	// fallback takes over (or the run fails with policy fail).
	gcfg, _ := globalcfg.Load()
	onStall := gcfg.StallPolicy()
	if onStall == agent.StallAsk {
		onStall = agent.StallFallback
	}
	out, err := be.Run(ctx, agent.Request{
		Role: role, Brief: text, Dir: runDir, Model: *model, Effort: *effort, Backend: be.Name(),
		// The memory of the original directory, not of the analysis snapshot.
		Context:     memoryContextOf(abs, text),
		IdleTimeout: gcfg.AgentIdle(), OnStall: onStall,
		Out: rep, ApproveACP: func(ctx context.Context, action string) bool {
			return approveDelegateACP(ctx, runDir, roleName, action)
		},
	})
	rep.Finish(out, err)
	if out != "" {
		fmt.Println(out)
	}
	return err
}

// backendsCmd lists and tests the configured backends.
func backendsCmd(args []string) error {
	fs := flag.NewFlagSet("backends", flag.ContinueOnError)
	dir := fs.String("dir", ".", "project directory")
	model := fs.String("model", "", "model for test")
	if len(args) == 0 {
		return fmt.Errorf("usage: bc backends ls | test <name> [--model m] [--dir d]")
	}
	sub, rest, name := args[0], args[1:], ""
	if len(rest) > 0 && !strings.HasPrefix(rest[0], "-") {
		name, rest = rest[0], rest[1:]
	}
	if err := fs.Parse(rest); err != nil {
		return err
	}
	abs, err := filepath.Abs(*dir)
	if err != nil {
		return err
	}
	reg, err := registry(abs)
	if err != nil {
		return err
	}
	switch sub {
	case "ls":
		for _, n := range reg.Names() {
			desc := "claude -p (built in)"
			if s, ok := reg.Specs[n]; ok {
				desc = strings.TrimSpace(s.Command + " " + strings.Join(s.Args, " "))
				if len(s.Fallback) > 0 {
					desc += "  → " + strings.Join(s.Fallback, " → ")
				}
			}
			fmt.Printf("%-12s %s\n", n, desc)
		}
		return nil
	case "test":
		if name == "" {
			return fmt.Errorf("usage: bc backends test <name>")
		}
		be, err := reg.Get(name)
		if err != nil {
			return err
		}
		ctx, cancel := context.WithTimeout(context.Background(), 3*time.Minute)
		defer cancel()
		out, err := be.Run(ctx, agent.Request{Role: agent.Role{Name: "test"}, Brief: "Reply with exactly: BC_OK", Dir: abs, Model: *model})
		if err != nil {
			return err
		}
		if !strings.Contains(out, "BC_OK") {
			return fmt.Errorf("unexpected answer: %q", out)
		}
		fmt.Println("ok:", out)
		return nil
	}
	return fmt.Errorf("unknown backends command %q (ls, test)", sub)
}

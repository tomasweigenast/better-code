package main

import (
	"encoding/json"
	"flag"
	"fmt"
	"strings"

	"github.com/tomasweigenast/better-code/internal/client"
	"github.com/tomasweigenast/better-code/internal/ipc"
	"github.com/tomasweigenast/better-code/internal/workflow"
)

const agentsUsage = `usage:
  bc agents ls                                    running workflow/plan agents (checks, headless stages)
  bc agents stop <id>                             stop one (its step fails; a stalled one stops waiting)
  bc agents switch <id> [--backend b] [--model m] [--effort e]
                                                  hand its work to another agent (also answers a stalled one)`

func agentsCmd(args []string) error {
	if len(args) == 0 {
		return fmt.Errorf("%s", agentsUsage)
	}
	req := ipc.Request{Op: ipc.OpAgents, Action: args[0]}
	switch args[0] {
	case "ls":
	case "stop":
		if len(args) != 2 {
			return fmt.Errorf("usage: bc agents stop <id>")
		}
		req.ID = args[1]
	case "switch":
		if len(args) < 2 || strings.HasPrefix(args[1], "-") {
			return fmt.Errorf("usage: bc agents switch <id> [--backend b] [--model m] [--effort e]")
		}
		fs := flag.NewFlagSet("switch", flag.ContinueOnError)
		var to workflow.AgentSpec
		fs.StringVar(&to.Backend, "backend", "", "backend that takes over (default claude)")
		fs.StringVar(&to.Model, "model", "", "model")
		fs.StringVar(&to.Effort, "effort", "", "effort")
		if err := fs.Parse(args[2:]); err != nil {
			return err
		}
		req.ID = args[1]
		req.Payload, _ = json.Marshal(to)
	default:
		return fmt.Errorf("unknown agents command %q\n\n%s", args[0], agentsUsage)
	}
	resp, err := client.Do(req)
	if err != nil {
		return err
	}
	if resp.Message != "" {
		fmt.Println(resp.Message)
	}
	return nil
}

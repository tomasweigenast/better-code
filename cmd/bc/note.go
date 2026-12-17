package main

import (
	"encoding/json"
	"flag"
	"fmt"
	"os"
	"path/filepath"
	"strings"

	"github.com/tomasweigenast/better-code/internal/client"
	"github.com/tomasweigenast/better-code/internal/ipc"
	"github.com/tomasweigenast/better-code/internal/notes"
	"github.com/tomasweigenast/better-code/internal/plan"
)

const noteUsage = `usage:
  bc note add [--kind info|risk|nit|handoff] [--to <stage|*>] "<title>" [< body]
                         leave a short note for other agents (plan stages, checks); the
                         title is one line (file:line + why), detail goes in the body (stdin)
  bc note ls [--for <stage>] [--from <stage>] [--kind k]
                         notes of this plan (or project), oldest first
  bc note get <id>       a note with its body
  bc result ok|fail "<one-line summary>"
                         a check agent's verdict (findings go in bc note add)`

// noteReq fills who is calling: the session, cwd and delegate role.
func noteReq(action string, payload any) ipc.Request {
	cwd, _ := os.Getwd()
	req := ipc.Request{Op: ipc.OpNote, Action: action, ID: os.Getenv("BC_SESSION_ID"), Dir: cwd, Stage: os.Getenv("BC_ROLE")}
	if payload != nil {
		req.Payload, _ = json.Marshal(payload)
	}
	return req
}

// noteDo sends a note request; when bc does not answer (daemon down, or a
// sandbox that blocks its socket) ls and get read the notes from disk, which
// a read-only sandbox still allows.
func noteDo(req ipc.Request) (*ipc.Response, error) {
	resp, err := client.Do(req)
	if err == nil || resp != nil || (req.Action != "ls" && req.Action != "get") {
		return resp, err
	}
	msg, derr := notesFromDisk(ipc.Home(), req)
	if derr != nil {
		return nil, fmt.Errorf("%w (%v)", err, derr)
	}
	fmt.Fprintln(os.Stderr, "(leído del disco: bc no responde)")
	return &ipc.Response{OK: true, Message: msg}, nil
}

// notesFromDisk serves ls and get from home/notes: the scope is the plan
// whose worktree holds the cwd, or else the cwd's project dir.
func notesFromDisk(home string, req ipc.Request) (string, error) {
	scope := notes.ScopeFor("", req.Dir)
	if planID, _, ok := plan.StageFromDir(home, req.Dir); ok {
		scope = notes.ScopeFor(planID, "")
	}
	st := &notes.Store{Dir: filepath.Join(home, "notes")}
	if req.Action == "get" {
		n, ok := st.Get(scope, req.Text)
		if !ok {
			return "", fmt.Errorf("no note %q here", req.Text)
		}
		return n.Full(), nil
	}
	var f notes.Filter
	if len(req.Payload) > 0 {
		if err := json.Unmarshal(req.Payload, &f); err != nil {
			return "", err
		}
	}
	return notes.Lines(st.List(scope, f)), nil
}

func noteCmd(args []string) error {
	if len(args) == 0 {
		return fmt.Errorf("%s", noteUsage)
	}
	sub, args := args[0], args[1:]
	fs := flag.NewFlagSet("note", flag.ContinueOnError)
	fs.Usage = func() { fmt.Fprintln(os.Stderr, noteUsage) }
	switch sub {
	case "add":
		kind := fs.String("kind", notes.KindInfo, "info, risk, nit or handoff")
		to := fs.String("to", "", "stage it is for (default everyone)")
		var text []string
		for len(args) > 0 {
			if err := fs.Parse(args); err != nil {
				return err
			}
			if fs.NArg() == 0 {
				break
			}
			text = append(text, fs.Arg(0))
			args = fs.Args()[1:]
		}
		body, err := readInput("")
		if err != nil {
			return err
		}
		n := notes.Note{Kind: *kind, To: *to, Agent: os.Getenv("BC_AGENT"), Title: strings.TrimSpace(strings.Join(text, " ")), Body: strings.TrimSpace(string(body))}
		resp, err := client.Do(noteReq("add", n))
		if err != nil {
			return err
		}
		fmt.Println(resp.ID)
		return nil
	case "ls":
		var f notes.Filter
		fs.StringVar(&f.For, "for", "", "addressed to this stage")
		fs.StringVar(&f.From, "from", "", "sent by this stage")
		fs.StringVar(&f.Kind, "kind", "", "of this kind")
		if err := fs.Parse(args); err != nil {
			return err
		}
		resp, err := noteDo(noteReq("ls", f))
		if err != nil {
			return err
		}
		if resp.Message == "" {
			fmt.Println("(sin notas)")
		} else {
			fmt.Println(resp.Message)
		}
		return nil
	case "get":
		if len(args) != 1 {
			return fmt.Errorf("usage: bc note get <id>")
		}
		req := noteReq("get", nil)
		req.Text = args[0]
		resp, err := noteDo(req)
		if err != nil {
			return err
		}
		fmt.Println(resp.Message)
		return nil
	}
	return fmt.Errorf("unknown note command %q\n\n%s", sub, noteUsage)
}

func resultCmd(args []string) error {
	if len(args) < 2 || (args[0] != notes.VerdictOK && args[0] != notes.VerdictFail) {
		return fmt.Errorf("usage: bc result ok|fail \"<one-line summary>\"")
	}
	n := notes.Note{Kind: notes.KindResult, Verdict: args[0], Agent: os.Getenv("BC_AGENT"), Title: strings.Join(args[1:], " ")}
	_, err := client.Do(noteReq("add", n))
	return err
}

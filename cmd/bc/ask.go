package main

import (
	"errors"
	"flag"
	"fmt"
	"net"
	"os"
	"strings"
	"time"

	"github.com/tomasweigenast/better-code/internal/client"
	"github.com/tomasweigenast/better-code/internal/ipc"
)

const askUsage = `usage:
  bc ask "<question>" [--timeout 9m]   ask the user (dashboard, Telegram, bc answer) and print the answer
  bc ask --wait <id> [--timeout 9m]    keep waiting for a question asked before
  bc answer <id> <text...>             answer a pending question
  bc questions                         list pending questions

bc ask waits up to --timeout (default 9m, under Claude Code's 10-minute Bash
limit). Without an answer by then it exits with code 3 and prints the question
id; the question stays pending until answered.`

// errNoAnswerYet makes bc ask exit with code 3.
var errNoAnswerYet = errors.New("no answer yet")

func askCmd(args []string) error {
	fs := flag.NewFlagSet("ask", flag.ContinueOnError)
	wait := fs.String("wait", "", "question id to keep waiting for")
	timeout := fs.Duration("timeout", 9*time.Minute, "how long to wait for the answer")
	fs.Usage = func() { fmt.Fprintln(os.Stderr, askUsage) }
	var text []string
	for len(args) > 0 { // flags before or after the question
		if err := fs.Parse(args); err != nil {
			return err
		}
		if fs.NArg() == 0 {
			break
		}
		text = append(text, fs.Arg(0))
		args = fs.Args()[1:]
	}
	id := *wait
	if id == "" {
		q := strings.TrimSpace(strings.Join(text, " "))
		if q == "" {
			return fmt.Errorf("%s", askUsage)
		}
		cwd, _ := os.Getwd()
		resp, err := client.DoTimeout(ipc.Request{Op: ipc.OpAsk, Action: "ask", Text: q, ID: os.Getenv("BC_SESSION_ID"),
			Dir: cwd, Stage: os.Getenv("BC_ROLE")}, 5*time.Second)
		if err != nil {
			return fmt.Errorf("bc ask needs the bc daemon: %w", err)
		}
		id = resp.ID
		fmt.Fprintf(os.Stderr, "pregunta %s enviada; esperando la respuesta del usuario...\n", id)
	}
	resp, err := client.DoTimeout(ipc.Request{Op: ipc.OpAsk, Action: "wait", ID: id}, *timeout)
	var ne net.Error
	if errors.As(err, &ne) && ne.Timeout() {
		fmt.Printf("Sin respuesta todavía (pregunta %s). Seguí esperando con: bc ask --wait %s\n", id, id)
		return errNoAnswerYet
	}
	if err != nil {
		return err
	}
	fmt.Println(resp.Message)
	return nil
}

func answerCmd(args []string) error {
	if len(args) < 2 {
		return fmt.Errorf("usage: bc answer <id> <text...>")
	}
	resp, err := client.Do(ipc.Request{Op: ipc.OpAsk, Action: "answer", ID: args[0], Text: strings.Join(args[1:], " ")})
	if err != nil {
		return err
	}
	fmt.Println(resp.Message)
	return nil
}

func questionsCmd() error {
	resp, err := client.Do(ipc.Request{Op: ipc.OpAsk, Action: "ls"})
	if err != nil {
		return err
	}
	fmt.Print(resp.Message)
	return nil
}

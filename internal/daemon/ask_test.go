package daemon_test

import (
	"errors"
	"io"
	"log/slog"
	"net"
	"strings"
	"testing"
	"time"

	"github.com/tomasweigenast/better-code/internal/client"
	"github.com/tomasweigenast/better-code/internal/daemon"
	"github.com/tomasweigenast/better-code/internal/ipc"
)

func TestAskWaitAnswer(t *testing.T) {
	t.Setenv("BC_HOME", t.TempDir())
	ln, err := daemon.Listen(ipc.SocketPath())
	if err != nil {
		t.Fatal(err)
	}
	defer ln.Close()
	d := daemon.New(slog.New(slog.NewTextHandler(io.Discard, nil)))
	go d.Serve(ln)
	ch, cancel := d.Subscribe()
	defer cancel()

	resp, err := client.Do(ipc.Request{Op: ipc.OpAsk, Action: "ask", Text: "¿borro el .pyc?", ID: "stale", Dir: "/tmp"})
	if err != nil || resp.ID == "" {
		t.Fatal(resp, err)
	}
	id := resp.ID
	if qs := d.QuestionList(); len(qs) != 1 || qs[0].Session != "" || qs[0].Text != "¿borro el .pyc?" {
		t.Fatalf("%+v (an unknown BC_SESSION_ID must be dropped)", qs)
	}

	// A wait whose client gives up leaves the question pending.
	if _, err := client.DoTimeout(ipc.Request{Op: ipc.OpAsk, Action: "wait", ID: id}, 100*time.Millisecond); err == nil {
		t.Fatal("wait must block")
	} else {
		var ne net.Error
		if !errors.As(err, &ne) || !ne.Timeout() {
			t.Fatal(err)
		}
	}
	ls, _ := client.Do(ipc.Request{Op: ipc.OpAsk, Action: "ls"})
	if !strings.Contains(ls.Message, id) {
		t.Fatal(ls.Message)
	}

	got := make(chan *ipc.Response, 1)
	go func() {
		r, err := client.Do(ipc.Request{Op: ipc.OpAsk, Action: "wait", ID: id})
		if err != nil {
			t.Error(err)
		}
		got <- r
	}()
	time.Sleep(50 * time.Millisecond)
	if err := d.AnswerQuestion(id, "sí, git rm"); err != nil {
		t.Fatal(err)
	}
	select {
	case r := <-got:
		if r == nil || r.Message != "sí, git rm" {
			t.Fatal(r)
		}
	case <-time.After(2 * time.Second):
		t.Fatal("wait did not return")
	}
	var actions []string
	for len(actions) < 2 {
		select {
		case e := <-ch:
			if e.Name == daemon.AskEvent {
				actions = append(actions, string(e.Payload))
			}
		case <-time.After(time.Second):
			t.Fatalf("events: %v", actions)
		}
	}
	if !strings.Contains(actions[0], `"asked"`) || !strings.Contains(actions[1], `"answered"`) {
		t.Fatal(actions)
	}
}

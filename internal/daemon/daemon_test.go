package daemon_test

import (
	"bufio"
	"encoding/json"
	"io"
	"log/slog"
	"net"
	"os"
	"path/filepath"
	"strings"
	"testing"
	"time"

	"github.com/tomasweigenast/better-code/internal/channel"
	"github.com/tomasweigenast/better-code/internal/client"
	"github.com/tomasweigenast/better-code/internal/daemon"
	"github.com/tomasweigenast/better-code/internal/ipc"
)

func TestDaemonRoundTrip(t *testing.T) {
	t.Setenv("BC_HOME", t.TempDir())
	ln, err := daemon.Listen(ipc.SocketPath())
	if err != nil {
		t.Fatal(err)
	}
	defer ln.Close()
	go daemon.New(slog.New(slog.NewTextHandler(io.Discard, nil))).Serve(ln)

	resp, err := client.Do(ipc.Request{Op: ipc.OpNew, Dir: t.TempDir(), Command: []string{"cat"}})
	if err != nil {
		t.Fatal(err)
	}
	id := resp.ID

	// attach and read frames
	c, err := net.Dial("unix", ipc.SocketPath())
	if err != nil {
		t.Fatal(err)
	}
	defer c.Close()
	b, _ := json.Marshal(ipc.Request{Op: ipc.OpAttach, ID: id})
	c.Write(append(b, '\n'))
	br := bufio.NewReader(c)
	if _, err := ipc.ReadResponse(br); err != nil {
		t.Fatal(err)
	}

	if _, err := client.Do(ipc.Request{Op: ipc.OpSend, ID: id, Text: "ping-123", Enter: true}); err != nil {
		t.Fatal(err)
	}
	var seen strings.Builder
	c.SetReadDeadline(time.Now().Add(3 * time.Second))
	for !strings.Contains(seen.String(), "ping-123") {
		typ, p, err := ipc.ReadFrame(br)
		if err != nil {
			t.Fatalf("read: %v (saw %q)", err, seen.String())
		}
		if typ == ipc.FrameData {
			seen.Write(p)
		}
	}

	ls, err := client.Do(ipc.Request{Op: ipc.OpLs})
	if err != nil || len(ls.Sessions) != 1 || !ls.Sessions[0].Running {
		t.Fatalf("ls: %+v %v", ls, err)
	}
	if _, err := client.Do(ipc.Request{Op: ipc.OpKill, ID: id}); err != nil {
		t.Fatal(err)
	}
	if _, err := client.Do(ipc.Request{Op: ipc.OpAttach, ID: "nope"}); err == nil {
		t.Fatal("expected error for unknown session")
	}
	_ = os.Remove(filepath.Join(ipc.Home(), "x"))
}

func TestHookEventsStream(t *testing.T) {
	t.Setenv("BC_HOME", t.TempDir())
	ln, err := daemon.Listen(ipc.SocketPath())
	if err != nil {
		t.Fatal(err)
	}
	defer ln.Close()
	go daemon.New(slog.New(slog.NewTextHandler(io.Discard, nil))).Serve(ln)

	c, err := client.Stream(ipc.Request{Op: ipc.OpEvents})
	if err != nil {
		t.Fatal(err)
	}
	defer c.Close()
	payload := json.RawMessage(`{"last_assistant_message":"listo"}`)
	if _, err := client.Do(ipc.Request{Op: ipc.OpHook, ID: "abc", Event: "Stop", Payload: payload}); err != nil {
		t.Fatal(err)
	}
	c.SetReadDeadline(time.Now().Add(2 * time.Second))
	line, err := bufio.NewReader(c).ReadString('\n')
	if err != nil || !strings.Contains(line, `"name":"Stop"`) || !strings.Contains(line, "listo") {
		t.Fatalf("got %q, %v", line, err)
	}
	if b, _ := os.ReadFile(filepath.Join(ipc.Home(), "events.jsonl")); !strings.Contains(string(b), "listo") {
		t.Fatal("event not persisted")
	}
}

var (
	_ channel.Control  = (*daemon.Daemon)(nil)
	_ channel.Workflow = (*daemon.Daemon)(nil)
	_ channel.Plans    = (*daemon.Daemon)(nil)
)

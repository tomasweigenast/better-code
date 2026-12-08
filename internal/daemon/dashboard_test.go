package daemon

import (
	"encoding/json"
	"io"
	"log/slog"
	"path/filepath"
	"strings"
	"testing"
	"time"
)

func TestSessionLifecycleEvents(t *testing.T) {
	t.Setenv("BC_HOME", t.TempDir())
	d := New(slog.New(slog.NewTextHandler(io.Discard, nil)))
	ch, cancel := d.Subscribe()
	defer cancel()
	id, err := d.NewSession(t.TempDir(), "", []string{"cat"}, 24, 80)
	if err != nil {
		t.Fatal(err)
	}
	backlog, out, stop, err := d.Attach(id)
	if err != nil {
		t.Fatal(err)
	}
	defer stop()
	_ = backlog
	if err := d.Raw(id, []byte("hi\r")); err != nil {
		t.Fatal(err)
	}
	select {
	case <-out:
	case <-time.After(3 * time.Second):
		t.Fatal("no echo")
	}
	if err := d.Kill(id); err != nil {
		t.Fatal(err)
	}
	var actions []string
	deadline := time.After(5 * time.Second)
	for len(actions) < 2 {
		select {
		case e := <-ch:
			if e.Name != SessionEvent || e.SessionID != id {
				continue
			}
			var n SessionNotice
			if err := json.Unmarshal(e.Payload, &n); err != nil {
				t.Fatal(err)
			}
			actions = append(actions, n.Action)
			if n.Action == "exit" && n.Info.Running {
				t.Fatal("exit event must report not running")
			}
		case <-deadline:
			t.Fatalf("events: %v", actions)
		}
	}
	if actions[0] != "start" || actions[1] != "exit" {
		t.Fatalf("%v", actions)
	}
	if s := d.Sessions(); len(s) != 1 || s[0].Rows != 24 || s[0].Cols != 80 {
		t.Fatalf("%+v", s)
	}
}

func TestNewSessionMissingDir(t *testing.T) {
	d := New(slog.New(slog.NewTextHandler(io.Discard, nil)))
	dir := filepath.Join(t.TempDir(), "--help")
	_, err := d.NewSession(dir, "", []string{"cat"}, 24, 80)
	if err == nil || !strings.Contains(err.Error(), "not a directory") {
		t.Fatalf("err = %v, want a not-a-directory error", err)
	}
}

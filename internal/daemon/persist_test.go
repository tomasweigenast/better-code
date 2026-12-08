package daemon

import (
	"io"
	"log/slog"
	"os"
	"path/filepath"
	"strings"
	"testing"
	"time"

	"github.com/tomasweigenast/better-code/internal/ipc"
)

// fakeClaude writes a script that records its args in <dir>/args and then
// stays alive like an idle claude.
func fakeClaude(t *testing.T) string {
	t.Helper()
	p := filepath.Join(t.TempDir(), "claude")
	script := "#!/bin/sh\nprintf '%s\\n' \"$@\" > \"$PWD/args\"\nexec cat\n"
	if err := os.WriteFile(p, []byte(script), 0o755); err != nil {
		t.Fatal(err)
	}
	return p
}

func newTestDaemon(t *testing.T, claude string) *Daemon {
	d := New(slog.New(slog.NewTextHandler(io.Discard, nil)))
	d.Claude = claude
	return d
}

// waitArgs returns the args the fake claude got in dir.
func waitArgs(t *testing.T, dir string) []string {
	t.Helper()
	for i := 0; i < 100; i++ {
		if b, err := os.ReadFile(filepath.Join(dir, "args")); err == nil && len(b) > 0 {
			return strings.Split(strings.TrimSpace(string(b)), "\n")
		}
		time.Sleep(20 * time.Millisecond)
	}
	t.Fatal("fake claude did not start")
	return nil
}

func argAfter(args []string, flag string) string {
	for i, a := range args {
		if a == flag && i+1 < len(args) {
			return args[i+1]
		}
	}
	return ""
}

func savedList(t *testing.T) []savedSession {
	t.Helper()
	l, err := loadSaved()
	if err != nil {
		t.Fatal(err)
	}
	return l
}

func waitExit(t *testing.T, d *Daemon, id string) {
	t.Helper()
	s, err := d.get(id)
	if err != nil {
		t.Fatal(err)
	}
	select {
	case <-s.Done():
	case <-time.After(3 * time.Second):
		t.Fatal("session did not exit")
	}
	// the exit goroutine runs after Done
	time.Sleep(50 * time.Millisecond)
}

func TestSessionPersistAndResume(t *testing.T) {
	t.Setenv("BC_HOME", t.TempDir())
	claude := fakeClaude(t)
	dir := t.TempDir()

	d := newTestDaemon(t, claude)
	id, err := d.NewSession(dir, "", nil, 30, 100)
	if err != nil {
		t.Fatal(err)
	}
	args := waitArgs(t, dir)
	cid := argAfter(args, "--session-id")
	if len(cid) != 36 {
		t.Fatalf("no --session-id uuid in %q", args)
	}
	l := savedList(t)
	if len(l) != 1 || l[0].ID != id || l[0].ClaudeID != cid || l[0].Dir != dir || l[0].Rows != 30 {
		t.Fatalf("saved %+v", l)
	}

	// /clear: claude reports a new session id in hooks.
	d.onHook(ipc.Request{ID: id, Event: "SessionStart", Payload: []byte(`{"session_id":"new-claude-id"}`)})
	if l := savedList(t); l[0].ClaudeID != "new-claude-id" {
		t.Fatalf("claude id not updated: %+v", l)
	}

	// The daemon stops: the session dies but stays saved.
	d.Shutdown()
	_ = d.Kill(id)
	waitExit(t, d, id)
	if len(savedList(t)) != 1 {
		t.Fatal("shutdown forgot the session")
	}

	// A new daemon resumes it with the same bc id.
	_ = os.Remove(filepath.Join(dir, "args"))
	d2 := newTestDaemon(t, claude)
	d2.Restore()
	s, err := d2.get(id)
	if err != nil {
		t.Fatal(err)
	}
	defer s.Kill()
	if !s.Info().Resumed {
		t.Fatal("not marked resumed")
	}
	args = waitArgs(t, dir)
	if argAfter(args, "--resume") != "new-claude-id" || argAfter(args, "--session-id") != "" {
		t.Fatalf("resume args %q", args)
	}

	// Ending on its own (no shutdown) forgets it.
	s.Kill()
	waitExit(t, d2, id)
	if l := savedList(t); len(l) != 0 {
		t.Fatalf("exited session still saved: %+v", l)
	}
}

func TestRestoreDropsMissingDir(t *testing.T) {
	t.Setenv("BC_HOME", t.TempDir())
	d := newTestDaemon(t, fakeClaude(t))
	d.saved["abc123"] = &savedSession{ID: "abc123", Dir: filepath.Join(t.TempDir(), "gone"), ClaudeID: newUUID()}
	d.persistLocked()

	d2 := newTestDaemon(t, d.Claude)
	d2.Restore()
	if len(d2.Sessions()) != 0 || len(savedList(t)) != 0 {
		t.Fatal("session with a missing dir was kept")
	}
}

func TestCustomCommandNotPersisted(t *testing.T) {
	t.Setenv("BC_HOME", t.TempDir())
	d := newTestDaemon(t, fakeClaude(t))
	id, err := d.NewSession(t.TempDir(), "", []string{"cat"}, 0, 0)
	if err != nil {
		t.Fatal(err)
	}
	defer d.Kill(id)
	if len(savedList(t)) != 0 {
		t.Fatal("custom command persisted")
	}
}

func TestSessionNames(t *testing.T) {
	t.Setenv("BC_HOME", t.TempDir())
	claude := fakeClaude(t)
	dir := t.TempDir()
	d := newTestDaemon(t, claude)

	id, err := d.NewSession(dir, "api", nil, 0, 0)
	if err != nil {
		t.Fatal(err)
	}
	if argAfter(waitArgs(t, dir), "--name") != "api" {
		t.Fatal("name not passed to claude")
	}
	// Same dir, another session: fine, but not with the same name.
	if _, err := d.NewSession(dir, "api", []string{"cat"}, 0, 0); err == nil {
		t.Fatal("duplicate name accepted")
	}
	other, err := d.NewSession(dir, "", []string{"cat"}, 0, 0)
	if err != nil {
		t.Fatal(err)
	}
	defer d.Kill(other)
	for _, bad := range []string{"has space", "-x", other, strings.Repeat("a", 41)} {
		if err := d.Rename(other, bad); err == nil {
			t.Fatalf("name %q accepted", bad)
		}
	}
	if err := d.Rename(other, "api"); err == nil {
		t.Fatal("rename to a taken name accepted")
	}

	// Names resolve wherever an id does.
	s, err := d.get("api")
	if err != nil || s.ID != id {
		t.Fatalf("get by name: %v %v", s, err)
	}
	if err := d.Rename("api", "web"); err != nil {
		t.Fatal(err)
	}
	if _, err := d.get("api"); err == nil {
		t.Fatal("old name still resolves")
	}
	if l := savedList(t); l[0].Name != "web" {
		t.Fatalf("rename not persisted: %+v", l)
	}

	// The name survives a daemon restart.
	d.Shutdown()
	_ = d.Kill(id)
	waitExit(t, d, id)
	_ = os.Remove(filepath.Join(dir, "args"))
	d2 := newTestDaemon(t, claude)
	d2.Restore()
	s, err = d2.get("web")
	if err != nil || s.ID != id {
		t.Fatalf("resumed session by name: %v %v", s, err)
	}
	defer s.Kill()
	if argAfter(waitArgs(t, dir), "--name") != "web" {
		t.Fatal("resumed without --name")
	}

	// A name freed by an exited session can be reused.
	if err := d.Rename(other, "web"); err != nil {
		t.Fatal(err)
	}
}

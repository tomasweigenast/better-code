package main

import (
	"os"
	"path/filepath"
	"strings"
	"testing"

	"github.com/tomasweigenast/better-code/internal/ipc"
	"github.com/tomasweigenast/better-code/internal/notes"
)

// Without a daemon (or with its socket blocked by a sandbox) bc note ls and
// get read the plan's notes from disk, the plan found from the worktree.
func TestNoteReadFromDisk(t *testing.T) {
	home := t.TempDir()
	t.Setenv("BC_HOME", home)
	wt := filepath.Join(home, "projects", "app-1234", "worktrees", "p1", "S2", "sub")
	if err := os.MkdirAll(wt, 0o700); err != nil {
		t.Fatal(err)
	}
	st := &notes.Store{Dir: filepath.Join(home, "notes")}
	sc := notes.ScopeFor("p1", "")
	st.Add(notes.Note{Scope: sc, Stage: "S1", Agent: "claude/opus", Kind: notes.KindHandoff, To: "S2", Title: "API en api.go", Body: "detalle"})
	st.Add(notes.Note{Scope: sc, Stage: "S1", Role: "review", Kind: notes.KindRisk, Title: "a.go:1: x"})

	req := ipc.Request{Op: ipc.OpNote, Action: "ls", Dir: wt}
	resp, err := noteDo(req)
	if err != nil {
		t.Fatal(err)
	}
	if !strings.Contains(resp.Message, "n1 [handoff → S2] S1 · implementador (claude/opus): API en api.go") || !strings.Contains(resp.Message, "n2 [risk]") {
		t.Fatalf("ls:\n%s", resp.Message)
	}
	req.Payload = []byte(`{"Kind":"risk"}`)
	if resp, err = noteDo(req); err != nil || strings.Contains(resp.Message, "n1") {
		t.Fatalf("filtered ls: %v %q", err, resp.Message)
	}
	req = ipc.Request{Op: ipc.OpNote, Action: "get", Dir: wt, Text: "n1"}
	if resp, err = noteDo(req); err != nil || !strings.HasSuffix(resp.Message, "\n\ndetalle") {
		t.Fatalf("get: %v %+v", err, resp)
	}
	// Adding still needs bc.
	if _, err := noteDo(ipc.Request{Op: ipc.OpNote, Action: "add", Dir: wt}); err == nil {
		t.Fatal("add without daemon succeeded")
	}
}

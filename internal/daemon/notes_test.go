package daemon

import (
	"context"
	"io"
	"log/slog"
	"os"
	"path/filepath"
	"testing"
	"time"

	"github.com/tomasweigenast/better-code/internal/notes"
	"github.com/tomasweigenast/better-code/internal/workflow"
)

// A check that could not reach bc (a sandbox) and only answered with tagged
// lines leaves its findings as notes anyway, with its role and agent.
func TestCheckAnswerBecomesNotes(t *testing.T) {
	t.Setenv("BC_HOME", t.TempDir())
	d := New(slog.New(slog.NewTextHandler(io.Discard, nil)))
	backends := "backends:\n  finds:\n    command: sh\n    args: [-c, 'printf \"RISK a.go:1: x\\nNIT b.go:2: y\\nRESULTADO: FALLA\\n\"']\n"
	if err := os.WriteFile(filepath.Join(d.Store.Home, "backends.yml"), []byte(backends), 0o600); err != nil {
		t.Fatal(err)
	}
	dir := t.TempDir()
	out, err := d.delegateAgent(context.Background(), workflow.Delegation{Role: "review", Brief: "b", Dir: dir,
		Agent: workflow.AgentSpec{Backend: "finds", Model: "m1"}})
	if err != nil {
		t.Fatal(err)
	}
	if workflow.Verdict(out, nil) != "fix" {
		t.Fatalf("verdict of %q", out)
	}
	ns := d.Notes.List(notes.ScopeFor("", dir), notes.Filter{})
	if len(ns) != 3 {
		t.Fatalf("notes: %+v", ns)
	}
	if ns[0].Kind != notes.KindRisk || ns[0].Title != "a.go:1: x" || ns[0].Role != "review" || ns[0].Agent != "finds/m1" {
		t.Fatalf("risk note: %+v", ns[0])
	}
	if ns[1].Kind != notes.KindNit || ns[2].Kind != notes.KindResult || ns[2].Verdict != notes.VerdictFail {
		t.Fatalf("notes: %+v", ns)
	}

	// A check that did send notes is not duplicated.
	dir2 := t.TempDir()
	start := time.Now()
	if _, err := d.Notes.Add(notes.Note{Scope: notes.ScopeFor("", dir2), Role: "review", Dir: dir2, Kind: notes.KindRisk, Title: "c.go:3: z"}); err != nil {
		t.Fatal(err)
	}
	if d.answerNotes("RISK c.go:3: z\nRESULTADO: FALLA", dir2, "review", "finds", start) {
		t.Fatal("saved notes again")
	}
	if n := len(d.Notes.List(notes.ScopeFor("", dir2), notes.Filter{})); n != 1 {
		t.Fatalf("%d notes", n)
	}
	// An answer with nothing tagged saves nothing.
	if d.answerNotes("todo bien", t.TempDir(), "review", "finds", start) {
		t.Fatal("saved notes from an untagged answer")
	}
}

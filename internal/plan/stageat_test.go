package plan

import (
	"io"
	"log/slog"
	"os"
	"path/filepath"
	"testing"

	"github.com/tomasweigenast/better-code/internal/workflow"
)

// A stage's agent finds its stage by its working directory even when BC_HOME
// is reached through a symlink (the agent's cwd is the physical path).
func TestStageAtThroughSymlinkedHome(t *testing.T) {
	real := t.TempDir()
	link := filepath.Join(t.TempDir(), "home")
	if err := os.Symlink(real, link); err != nil {
		t.Fatal(err)
	}
	repo := t.TempDir()
	store := workflow.Store{Home: link}
	e := NewEngine(nil, nil, nil, store, slog.New(slog.NewTextHandler(io.Discard, nil)))
	st := &State{ID: "plan1", Project: repo}
	e.runs[key("plan1", "A1")] = &stageRun{plan: st, stage: "A1"}

	wt := e.worktree(st, "A1")
	if err := os.MkdirAll(wt, 0o755); err != nil {
		t.Fatal(err)
	}
	physical, err := filepath.EvalSymlinks(wt)
	if err != nil {
		t.Fatal(err)
	}
	for _, dir := range []string{physical, filepath.Join(physical, "sub")} {
		_ = os.MkdirAll(dir, 0o755)
		planID, stage, _, ok := e.StageAt(dir, "")
		if !ok || planID != "plan1" || stage != "A1" {
			t.Fatalf("StageAt(%s) = %q %q %v", dir, planID, stage, ok)
		}
	}
	if _, _, _, ok := e.StageAt(repo, ""); ok {
		t.Fatal("the repository itself is not a stage worktree")
	}
}

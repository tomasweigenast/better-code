package main

import (
	"encoding/json"
	"os"
	"path/filepath"
	"testing"

	"github.com/tomasweigenast/better-code/internal/plan"
)

func TestResolvePlanArg(t *testing.T) {
	t.Setenv("HOME", t.TempDir())
	project := t.TempDir()
	want := filepath.Join(plan.SourceDir(store(), project, "m9"), "plan.yml")
	if got := resolvePlanArg("m9", project); got != want {
		t.Fatalf("got %s want %s", got, want)
	}
	// an existing file wins over the name
	file := filepath.Join(t.TempDir(), "plan.yml")
	if err := os.WriteFile(file, nil, 0o600); err != nil {
		t.Fatal(err)
	}
	if got := resolvePlanArg(file, project); got != file {
		t.Fatalf("got %s", got)
	}
	// paths are not ids
	if got := resolvePlanArg(".plan/m9/plan.yml", project); got != ".plan/m9/plan.yml" {
		t.Fatalf("got %s", got)
	}
}

func TestPlanStepRequest(t *testing.T) {
	req, err := planStepRequest([]string{"p1", "pr", "done", "--note", "https://x/pr/1"})
	if err != nil || req.Action != "step" || req.ID != "p1" || req.Stage != "pr" {
		t.Fatal(req, err)
	}
	var r StepReport
	if err := json.Unmarshal(req.Payload, &r); err != nil || r.Status != "done" || r.Note != "https://x/pr/1" {
		t.Fatal(r, err)
	}
	for _, bad := range [][]string{{"p1", "merge"}, {"p1", "merge", "ok"}} {
		if _, err := planStepRequest(bad); err == nil {
			t.Error(bad, "accepted")
		}
	}
}

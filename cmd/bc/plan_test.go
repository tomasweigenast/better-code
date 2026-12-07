package main

import (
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

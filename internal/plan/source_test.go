package plan

import (
	"os"
	"path/filepath"
	"testing"
)

func TestSourceDirSurvivesResubmitAndDelete(t *testing.T) {
	e, _, _, repo := setup(t, nil)
	src := e.SourceDir(repo, "sd")
	if filepath.Dir(src) != filepath.Join(e.PlansDir(repo), "sd") || filepath.Base(src) != "src" {
		t.Fatalf("src=%s", src)
	}
	if err := os.MkdirAll(src, 0o700); err != nil {
		t.Fatal(err)
	}
	readme := filepath.Join(src, "README.md")
	if err := os.WriteFile(readme, []byte("audit"), 0o600); err != nil {
		t.Fatal(err)
	}
	// a sources dir alone must not make the first submit pick a suffixed id
	s, err := e.Submit(repo, mustParse(t, "name: sd\nstages:\n- {id: A, prompt: a}\n"), "", false)
	if err != nil || s.ID != "sd" {
		t.Fatalf("id=%v err=%v", s, err)
	}
	if _, err := e.Submit(repo, mustParse(t, "name: sd\ntitle: v2\nstages:\n- {id: A, prompt: a}\n"), "", false); err != nil {
		t.Fatal(err)
	}
	if _, err := os.Stat(readme); err != nil {
		t.Fatalf("replace must keep src/: %v", err)
	}
	if err := e.Delete("sd"); err != nil {
		t.Fatal(err)
	}
	if _, err := os.Stat(src); !os.IsNotExist(err) {
		t.Fatalf("rm must delete src/: %v", err)
	}
}

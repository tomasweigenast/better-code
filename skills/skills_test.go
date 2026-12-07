package skills

import (
	"os"
	"path/filepath"
	"strings"
	"testing"
)

func TestInstall(t *testing.T) {
	root := t.TempDir()
	names, err := Install(root)
	if err != nil || len(names) != len(Names()) || len(names) < 4 {
		t.Fatalf("names=%v err=%v", names, err)
	}
	b, err := os.ReadFile(filepath.Join(root, "bc-delegate", "SKILL.md"))
	if err != nil || !strings.HasPrefix(string(b), "---\nname: bc-delegate") {
		t.Fatalf("bad skill: %v %q", err, b)
	}
	for _, n := range Names() {
		b, _ := content(n)
		if !strings.HasPrefix(string(b), "---\nname: "+n+"\n") {
			t.Errorf("%s: front matter name must match the directory", n)
		}
	}
	if _, err := Install(root, "nope"); err == nil {
		t.Fatal("unknown skill")
	}
}

func TestUninstallKeepsEdited(t *testing.T) {
	root := t.TempDir()
	Install(root, "bc-read", "bc-review")
	os.WriteFile(filepath.Join(root, "bc-review", "SKILL.md"), []byte("mine"), 0o644)
	if Status(root, "bc-review") != "modified" || Status(root, "bc-read") != "current" || Status(root, "bc-tests") != "missing" {
		t.Fatal("status")
	}
	rm, skip, err := Uninstall(root)
	if err != nil || len(rm) != 1 || rm[0] != "bc-read" || len(skip) != 1 {
		t.Fatal(rm, skip, err)
	}
	if _, err := os.Stat(filepath.Join(root, "bc-read")); !os.IsNotExist(err) {
		t.Fatal("dir must be removed")
	}
}

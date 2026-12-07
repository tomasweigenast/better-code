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

func TestKnownHasCurrent(t *testing.T) {
	for _, n := range Names() {
		b, _ := content(n)
		if !known(n, hash(b)) {
			t.Errorf("skills/known.txt is missing the current %s; append this line:\n%s %s", n, n, hash(b))
		}
	}
}

func TestUpdateOnlyOutdated(t *testing.T) {
	root := t.TempDir()
	Install(root, "bc-read", "bc-review")
	// A version bc shipped before (registered in known.txt) vs a user edit.
	old := []byte("old bc-read")
	knownTxt += "\nbc-read " + hash(old) + "\n"
	os.WriteFile(filepath.Join(root, "bc-read", "SKILL.md"), old, 0o644)
	os.WriteFile(filepath.Join(root, "bc-review", "SKILL.md"), []byte("mine"), 0o644)
	if Status(root, "bc-read") != Outdated || Status(root, "bc-review") != Modified {
		t.Fatal(Status(root, "bc-read"), Status(root, "bc-review"))
	}
	up, err := Update(root)
	if err != nil || len(up) != len(Names())-1 {
		t.Fatal(up, err)
	}
	// Outdated updated, new skills added, edits kept.
	if Status(root, "bc-read") != Current || Status(root, "bc-review") != Modified || Status(root, "bc-tests") != Current {
		t.Fatal("after update")
	}
	empty := t.TempDir()
	if up, _ := Update(empty); len(up) != 0 {
		t.Fatal("a root without bc skills gets nothing:", up)
	}
}

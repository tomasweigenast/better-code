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
	if err != nil || len(names) != 3 {
		t.Fatalf("names=%v err=%v", names, err)
	}
	b, err := os.ReadFile(filepath.Join(root, "bc-delegate", "SKILL.md"))
	if err != nil || !strings.HasPrefix(string(b), "---\nname: bc-delegate") {
		t.Fatalf("bad skill: %v %q", err, b)
	}
}

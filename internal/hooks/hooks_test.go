package hooks

import (
	"encoding/json"
	"os"
	"path/filepath"
	"strings"
	"testing"
)

func TestInstallMergesAndIsIdempotent(t *testing.T) {
	dir := t.TempDir()
	p := filepath.Join(dir, ".claude", "settings.local.json")
	os.MkdirAll(filepath.Dir(p), 0o755)
	os.WriteFile(p, []byte(`{"permissions":{"allow":["Bash(ls)"]},"hooks":{"Stop":[{"hooks":[{"type":"command","command":"mine"}]}]}}`), 0o644)
	for i := 0; i < 2; i++ {
		if _, err := Install(dir, "/bin/bc"); err != nil {
			t.Fatal(err)
		}
	}
	b, _ := os.ReadFile(p)
	var m map[string]any
	json.Unmarshal(b, &m)
	if m["permissions"] == nil {
		t.Fatal("lost permissions")
	}
	if n := strings.Count(string(b), `hook Stop`); n != 1 {
		t.Fatalf("bc Stop hook count = %d\n%s", n, b)
	}
	if !strings.Contains(string(b), `"mine"`) {
		t.Fatal("lost existing hook")
	}
}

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

func TestSettingsDeniesNativeAgents(t *testing.T) {
	var m map[string]any
	if err := json.Unmarshal([]byte(SettingsJSON("/bin/bc")), &m); err != nil {
		t.Fatal(err)
	}
	pre := m["hooks"].(map[string]any)["PreToolUse"].([]any)[0].(map[string]any)
	if pre["matcher"] != SubagentTool {
		t.Fatalf("matcher = %v", pre["matcher"])
	}
	if !json.Valid([]byte(DenyNativeAgent)) {
		t.Fatal("deny output is not valid JSON")
	}
}

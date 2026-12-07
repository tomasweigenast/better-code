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
	if pre["matcher"] != AllTools {
		t.Fatalf("matcher = %v", pre["matcher"])
	}
	if !json.Valid([]byte(DenyNativeAgent())) {
		t.Fatal("deny output is not valid JSON")
	}
}

func TestSettingsLiveHooks(t *testing.T) {
	m := Settings("/bin/bc")
	h := m["hooks"].(map[string]any)
	for _, ev := range []string{"PermissionRequest", "PostToolUse", "PreCompact"} {
		if h[ev] == nil {
			t.Fatalf("missing %s", ev)
		}
	}
	if post := h["PostToolUse"].([]any)[0].(map[string]any); post["matcher"] != AllTools {
		t.Fatal(post)
	}
	if sl, _ := m["statusLine"].(map[string]any); !strings.Contains(sl["command"].(string), "statusline") {
		t.Fatal(m["statusLine"])
	}
}

func TestMergeUnmergeRoundTrip(t *testing.T) {
	p := filepath.Join(t.TempDir(), "settings.json")
	orig := `{"model":"opus","hooks":{"PreToolUse":[{"matcher":"Read|Bash","hooks":[{"type":"command","command":"other"}]}]}}`
	os.WriteFile(p, []byte(orig), 0o600)
	es := []Entry{ReadGuardEntry("/bin/bc")}
	if miss, _ := Plan(p, es); len(miss) != 1 {
		t.Fatal("plan", miss)
	}
	if n, err := Merge(p, es); n != 1 || err != nil {
		t.Fatal(n, err)
	}
	if n, _ := Merge(p, es); n != 0 {
		t.Fatal("merge must be idempotent")
	}
	if fi, _ := os.Stat(p); fi.Mode().Perm() != 0o600 {
		t.Fatal("mode not kept", fi.Mode())
	}
	if n, err := Unmerge(p, es); n != 1 || err != nil {
		t.Fatal(n, err)
	}
	b, _ := os.ReadFile(p)
	var got, want any
	json.Unmarshal(b, &got)
	json.Unmarshal([]byte(orig), &want)
	gb, _ := json.Marshal(got)
	wb, _ := json.Marshal(want)
	if string(gb) != string(wb) {
		t.Fatalf("uninstall must restore:\n%s\n%s", gb, wb)
	}
	os.WriteFile(p, []byte(`{"hooks":[]}`), 0o600)
	if _, err := Merge(p, es); err == nil {
		t.Fatal("hooks must be an object")
	}
}

func TestReadGuard(t *testing.T) {
	dir := t.TempDir()
	t.Setenv("CLAUDE_PROJECT_DIR", "")
	big := filepath.Join(dir, "big.go")
	os.WriteFile(big, []byte(strings.Repeat("x\n", 50)), 0o644)
	os.WriteFile(filepath.Join(dir, "small.go"), []byte("x\n"), 0o644)
	call := func(tool, input string) string {
		return ReadGuard([]byte(`{"tool_name":"`+tool+`","cwd":"`+dir+`","tool_input":`+input+`}`), 20)
	}
	deny := func(s string) bool { return strings.Contains(s, `"deny"`) }
	cases := []struct {
		tool, input string
		want        bool
	}{
		{"Read", `{"file_path":"` + big + `"}`, true},
		{"Read", `{"file_path":"` + big + `","limit":10}`, false},
		{"Read", `{"file_path":"` + big + `","limit":100}`, true},
		{"Read", `{"file_path":"small.go"}`, false},
		{"Read", `{"file_path":"/etc/hosts"}`, false}, // outside the project
		{"Read", `{"file_path":"` + filepath.Join(dir, "nope") + `"}`, false},
		{"Bash", `{"command":"cat big.go"}`, true},
		{"Bash", `{"command":"cat 'big.go'"}`, true},
		{"Bash", `{"command":"cat big.go | head"}`, false},
		{"Bash", `{"command":"head big.go"}`, false},
		{"Bash", `{"command":"head -n 10 big.go"}`, false},
		{"Bash", `{"command":"head -n 100 big.go"}`, true},
		{"Bash", `{"command":"tail -n +2 big.go"}`, true},
		{"Bash", `{"command":"tail -f big.go"}`, false},
		{"Bash", `{"command":"cat small.go"}`, false},
		{"Bash", `{"command":"wc -l big.go"}`, false},
		{"Grep", `{}`, false},
	}
	for _, c := range cases {
		if got := deny(call(c.tool, c.input)); got != c.want {
			t.Errorf("%s %s: deny=%v want %v", c.tool, c.input, got, c.want)
		}
	}
	if ReadGuard([]byte("not json"), 20) != "" || ReadGuard([]byte(`{"tool_name":"Read"}`), 0) != "" {
		t.Fatal("bad input / disabled must pass")
	}
	if !json.Valid([]byte(call("Read", `{"file_path":"`+big+`"}`))) {
		t.Fatal("deny must be JSON")
	}
}

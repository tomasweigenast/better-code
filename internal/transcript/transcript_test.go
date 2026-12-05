package transcript

import (
	"os"
	"path/filepath"
	"testing"
)

func TestLastAssistantText(t *testing.T) {
	p := filepath.Join(t.TempDir(), "t.jsonl")
	os.WriteFile(p, []byte(`{"type":"user","message":{"content":"hi"}}
{"type":"assistant","message":{"content":[{"type":"text","text":"first"}]}}
{"type":"assistant","message":{"content":[{"type":"tool_use","name":"Bash"}]}}
{"type":"assistant","message":{"content":[{"type":"text","text":"final"},{"type":"text","text":"answer"}]}}
`), 0o644)
	got, err := LastAssistantText(p)
	if err != nil || got != "final\nanswer" {
		t.Fatalf("got %q, %v", got, err)
	}
}

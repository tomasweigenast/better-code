package main

import (
	"bytes"
	"os"
	"path/filepath"
	"strings"
	"testing"
)

const fakeStatus = `{"model":{"display_name":"Opus"},"cost":{"total_cost_usd":1.5},"context_window":{"context_window_size":200000,"current_usage":{"input_tokens":50000}}}`

func TestStatusLineDefault(t *testing.T) {
	t.Setenv("BC_SESSION_ID", "")
	t.Setenv("CLAUDE_PROJECT_DIR", t.TempDir())
	t.Setenv("CLAUDE_CONFIG_DIR", t.TempDir())
	var out bytes.Buffer
	if err := statusLine(strings.NewReader(fakeStatus), &out); err != nil {
		t.Fatal(err)
	}
	if got := strings.TrimSpace(out.String()); got != "bc · Opus · ctx 25% · $1.50" {
		t.Fatalf("%q", got)
	}
}

func TestStatusLineWrapsUserCommand(t *testing.T) {
	t.Setenv("BC_SESSION_ID", "")
	proj := t.TempDir()
	t.Setenv("CLAUDE_PROJECT_DIR", proj)
	t.Setenv("CLAUDE_CONFIG_DIR", t.TempDir())
	os.MkdirAll(filepath.Join(proj, ".claude"), 0o755)
	os.WriteFile(filepath.Join(proj, ".claude", "settings.json"),
		[]byte(`{"statusLine":{"type":"command","command":"sh -c 'printf mine:; cat | head -c 9'"}}`), 0o644)
	var out bytes.Buffer
	if err := statusLine(strings.NewReader(fakeStatus), &out); err != nil {
		t.Fatal(err)
	}
	if got := out.String(); got != `mine:{"model":` {
		t.Fatalf("%q", got)
	}
}

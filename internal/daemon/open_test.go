package daemon

import (
	"io"
	"log/slog"
	"strings"
	"testing"
)

func TestEditorCommand(t *testing.T) {
	if got := strings.Join(EditorCommand("cursor -n", "/w"), " "); got != "cursor -n /w" {
		t.Fatal(got)
	}
	if got := EditorCommand("", "/w"); got[len(got)-1] != "/w" {
		t.Fatal(got)
	}
}

func TestOpenInEditorRefusesUnknownDirs(t *testing.T) {
	t.Setenv("BC_HOME", t.TempDir())
	d := New(slog.New(slog.NewTextHandler(io.Discard, nil)))
	if _, err := d.OpenInEditor("/etc"); err == nil {
		t.Fatal("unknown dirs must be refused")
	}
}

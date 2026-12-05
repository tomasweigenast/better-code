package agent

import (
	"context"
	"os"
	"path/filepath"
	"strings"
	"testing"
)

func TestArgs(t *testing.T) {
	a := Claude{}.Args(Request{Role: Roles["tests"], Effort: "high"})
	j := strings.Join(a, " ")
	for _, want := range []string{"-p", "--disallowedTools Agent", "--model sonnet", "--effort high", "--permission-mode acceptEdits"} {
		if !strings.Contains(j, want) {
			t.Errorf("missing %q in %s", want, j)
		}
	}
	if strings.Contains(strings.Join(Claude{}.Args(Request{Role: Roles["review"]}), " "), "acceptEdits") {
		t.Error("review must be read-only")
	}
}

func TestRunWithFakeClaude(t *testing.T) {
	dir := t.TempDir()
	bin := filepath.Join(dir, "fake")
	os.WriteFile(bin, []byte("#!/bin/sh\necho \"session=[$BC_SESSION_ID] delegated=$BC_DELEGATED\"\ncat\n"), 0o755)
	t.Setenv("BC_SESSION_ID", "parent")
	out, err := Claude{Bin: bin}.Run(context.Background(), Request{Role: Roles["review"], Brief: "mirá esto", Dir: dir})
	if err != nil {
		t.Fatal(err)
	}
	if !strings.Contains(out, "session=[] delegated=1") || !strings.HasSuffix(out, "mirá esto") {
		t.Fatalf("out = %q", out)
	}
	if _, err := (Claude{Bin: "/nonexistent"}).Run(context.Background(), Request{Role: Roles["review"]}); err == nil {
		t.Fatal("expected error")
	}
}

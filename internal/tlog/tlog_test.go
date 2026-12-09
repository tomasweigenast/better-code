package tlog

import (
	"bytes"
	"encoding/json"
	"strings"
	"testing"
)

func TestEmitTextFallback(t *testing.T) {
	var b bytes.Buffer
	Emit(&b, Entry{Kind: KindPhase, Text: "implementing"})
	Emit(&b, Entry{Kind: KindSent, Role: "implement", Text: "a\nb"})
	Emit(&b, Entry{Kind: KindTool, Text: "Bash: ls"})
	Emit(&b, Entry{Kind: KindResult, ID: "x", Output: "hidden"})
	want := "\n[bc] ── implementing ──\n\n[bc] brief (implement):\n  │ a\n  │ b\n[bc] ─────\n  → Bash: ls\n"
	if b.String() != want {
		t.Fatalf("got %q", b.String())
	}
}

func TestEncoderAndStep(t *testing.T) {
	var b bytes.Buffer
	w := WithStep(&Encoder{W: &b}, "review")
	_, _ = w.Write([]byte("raw\n"))
	Emit(w, Entry{Kind: KindAgent, Text: "hi"})
	lines := strings.Split(strings.TrimSpace(b.String()), "\n")
	if len(lines) != 2 {
		t.Fatalf("lines: %q", b.String())
	}
	var e Entry
	if err := json.Unmarshal([]byte(lines[0]), &e); err != nil || e.Kind != KindOutput || e.Text != "raw\n" || e.Step != "review" || e.Time.IsZero() {
		t.Fatalf("entry %+v %v", e, err)
	}
}

func TestStepText(t *testing.T) {
	var b bytes.Buffer
	Emit(WithStep(&b, "lint"), Entry{Kind: KindAgent, Text: "a\nb"})
	if b.String() != "[lint] a\n[lint] b\n" {
		t.Fatalf("got %q", b.String())
	}
}

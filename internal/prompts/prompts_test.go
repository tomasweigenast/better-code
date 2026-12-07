package prompts

import (
	"os"
	"path/filepath"
	"strings"
	"testing"
)

func TestDefaultsValidate(t *testing.T) {
	for _, p := range List() {
		if err := Validate(p.Key, p.Default); err != nil {
			t.Errorf("%s: %v", p.Key, err)
		}
	}
}

func TestRenderDefaultsOnly(t *testing.T) {
	Use("")
	got := Render("workflow.reject", map[string]any{"Feedback": "falta X"})
	if !strings.Contains(got, "falta X") {
		t.Fatalf("got %q", got)
	}
	// Missing vars render empty, never "<no value>".
	if got := Render("plan.merge", map[string]any{"Plan": "p"}); strings.Contains(got, "no value") {
		t.Fatalf("got %q", got)
	}
}

func TestOverrideSetResetReload(t *testing.T) {
	p := filepath.Join(t.TempDir(), "prompts.yml")
	Use(p)
	defer Use("")
	if err := Set("workflow.reject", "NO: {{.Nope}}"); err == nil {
		t.Fatal("unknown field accepted")
	}
	if err := Set("workflow.reject", "Corregí: {{.Feedback}}"); err != nil {
		t.Fatal(err)
	}
	if got := Render("workflow.reject", map[string]any{"Feedback": "a"}); got != "Corregí: a" {
		t.Fatalf("got %q", got)
	}
	// Hand edit is picked up.
	if err := os.WriteFile(p, []byte("workflow.reject: \"Mano: {{.Feedback}} !!\"\n"), 0o600); err != nil {
		t.Fatal(err)
	}
	if got := Render("workflow.reject", map[string]any{"Feedback": "b"}); got != "Mano: b !!" {
		t.Fatalf("got %q", got)
	}
	// A broken override falls back to the default.
	if err := os.WriteFile(p, []byte("workflow.reject: \"{{.Feedback\"\n"), 0o600); err != nil {
		t.Fatal(err)
	}
	if got := Render("workflow.reject", map[string]any{"Feedback": "c"}); !strings.Contains(got, "No aprobé") {
		t.Fatalf("got %q", got)
	}
	if err := Reset("workflow.reject"); err != nil {
		t.Fatal(err)
	}
	if len(Overrides()) != 0 {
		t.Fatalf("overrides left: %v", Overrides())
	}
}

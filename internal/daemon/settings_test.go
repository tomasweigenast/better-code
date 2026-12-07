package daemon

import (
	"io"
	"log/slog"
	"os"
	"path/filepath"
	"strings"
	"testing"

	"github.com/tomasweigenast/better-code/internal/prompts"
)

func TestSettings(t *testing.T) {
	home := t.TempDir()
	t.Setenv("BC_HOME", home)
	t.Setenv("BC_TELEGRAM_TOKEN", "")
	d := New(slog.New(slog.NewTextHandler(io.Discard, nil)))

	// Backends: invalid YAML is rejected and nothing is written.
	if err := d.SaveBackendSettings("backends: {x: {nope: 1}}\n"); err == nil {
		t.Fatal("invalid backends accepted")
	}
	if _, err := os.Stat(filepath.Join(home, "backends.yml")); !os.IsNotExist(err) {
		t.Fatal("invalid backends written")
	}
	if f, _ := d.BackendSettings(); !strings.Contains(f.YAML, "Backends") {
		t.Fatal("example expected when missing:", f.YAML)
	}
	if err := d.SaveBackendSettings("backends: {}\n"); err != nil {
		t.Fatal(err)
	}

	// Projects: validated, stored outside the repo.
	repo := t.TempDir()
	if err := d.SaveProjectSettings(repo, "on_done: maybe\n"); err == nil {
		t.Fatal("invalid on_done accepted")
	}
	if err := d.SaveProjectSettings(repo, "on_done: auto\npipeline: [review]\n"); err != nil {
		t.Fatal(err)
	}
	ps, err := d.ProjectSettings()
	if err != nil || len(ps) != 1 || !ps[0].Stored || !strings.Contains(ps[0].YAML, "on_done: auto") {
		t.Fatalf("%+v %v", ps, err)
	}

	// Telegram: token kept when empty, never required to be re-sent.
	if err := d.SaveTelegramSettings(nil, "1:abc"); err == nil {
		t.Fatal("token without users accepted")
	}
	if err := d.SaveTelegramSettings([]int64{7}, "1:abc"); err != nil {
		t.Fatal(err)
	}
	if err := d.SaveTelegramSettings([]int64{7, 8}, ""); err != nil {
		t.Fatal(err)
	}
	tg, _ := d.TelegramSettings()
	if !tg.TokenSet || len(tg.Users) != 2 {
		t.Fatalf("%+v", tg)
	}

	// Prompts.
	prompts.Use(filepath.Join(home, "prompts.yml"))
	defer prompts.Use("")
	if err := d.SavePrompt("workflow.reject", "Arreglá: {{.Feedback}}"); err != nil {
		t.Fatal(err)
	}
	list, _ := d.PromptSettings()
	for _, p := range list {
		if p.Key == "workflow.reject" && (!p.Custom || p.Value != "Arreglá: {{.Feedback}}") {
			t.Fatalf("%+v", p)
		}
	}
	if err := d.ResetPrompt("workflow.reject"); err != nil {
		t.Fatal(err)
	}
}

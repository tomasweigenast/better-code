package daemon

import (
	"io"
	"log/slog"
	"os"
	"path/filepath"
	"testing"

	"github.com/tomasweigenast/better-code/internal/agent"
	"github.com/tomasweigenast/better-code/internal/dashboard"
	"github.com/tomasweigenast/better-code/internal/prompts"
	"github.com/tomasweigenast/better-code/internal/workflow"
)

func TestSettings(t *testing.T) {
	home := t.TempDir()
	t.Setenv("BC_HOME", home)
	t.Setenv("BC_TELEGRAM_TOKEN", "")
	d := New(slog.New(slog.NewTextHandler(io.Discard, nil)))

	repo := t.TempDir()

	// Backends: invalid specs are rejected and nothing is written.
	if err := d.SaveBackendSettings("", map[string]agent.ExecSpec{"x": {}}); err == nil {
		t.Fatal("backend without command accepted")
	}
	if err := d.SaveBackendSettings("", map[string]agent.ExecSpec{"claude": {Command: "sh"}}); err == nil {
		t.Fatal("claude redefined")
	}
	if err := d.SaveBackendSettings("", map[string]agent.ExecSpec{"x": {Command: "sh", Input: "argument"}}); err == nil {
		t.Fatal("input argument without {prompt} accepted")
	}
	if _, err := os.Stat(filepath.Join(home, "backends.yml")); !os.IsNotExist(err) {
		t.Fatal("invalid backends written")
	}
	if b, _ := d.BackendSettings(""); b.Exists || len(b.Backends) != 0 || len(b.Presets) == 0 {
		t.Fatalf("%+v", b)
	}
	if err := d.SaveBackendSettings("", map[string]agent.ExecSpec{
		"shell": {Command: "sh", Args: []string{"-c", "{prompt}"}, Input: "argument", Models: map[string]string{"opus": "big"}},
		"gone":  {Command: "no-such-command-bc"},
	}); err != nil {
		t.Fatal(err)
	}
	b, err := d.BackendSettings("")
	if err != nil || len(b.Backends) != 2 || b.Backends[0].Name != "gone" || b.Backends[0].Installed || !b.Backends[1].Installed ||
		b.Backends[1].Spec.Models["opus"] != "big" {
		t.Fatalf("%+v %v", b, err)
	}
	// A project override may fall back to a global backend.
	if err := d.SaveBackendSettings(repo, map[string]agent.ExecSpec{"local": {Command: "sh", Fallback: []string{"shell"}}}); err != nil {
		t.Fatal(err)
	}
	if err := d.SaveBackendSettings(repo, map[string]agent.ExecSpec{"local": {Command: "sh", Fallback: []string{"nope"}}}); err == nil {
		t.Fatal("unknown fallback accepted")
	}
	pb, err := d.BackendSettings(repo)
	if err != nil {
		t.Fatal(err)
	}
	if len(pb.Backends) != 1 || len(pb.Inherited) != 2 {
		t.Fatalf("%+v", pb)
	}
	if reg, err := d.Registry(repo); err != nil || len(reg.Names()) != 4 {
		t.Fatal(reg, err)
	}

	// Projects: validated, stored outside the repo; legacy pipeline + checks
	// show up as steps.
	if err := d.SaveProjectSettings(repo, dashboard.ProjectConfig{OnDone: "maybe"}); err == nil {
		t.Fatal("invalid on_done accepted")
	}
	legacy := workflow.Default()
	legacy.Checks = map[string]workflow.AgentSpec{"review": {Model: "opus"}}
	if err := d.Store.Save(repo, legacy); err != nil {
		t.Fatal(err)
	}
	ps, err := d.ProjectSettings()
	if err != nil || len(ps) != 1 || !ps[0].Stored || len(ps[0].Config.Steps) != 2 || ps[0].Config.Steps[0][0].Model != "opus" {
		t.Fatalf("%+v %v", ps, err)
	}
	pc := ps[0].Config
	pc.OnDone = "auto"
	pc.Steps = append(pc.Steps[:1], workflow.Group{{Name: "lint", Role: "custom", Prompt: "run the linter"}, {Role: "tests"}})
	pc.ReadGuard.MinLines = 500
	if err := d.SaveProjectSettings(repo, pc); err != nil {
		t.Fatal(err)
	}
	cfg, _ := d.Store.Load(repo)
	g := cfg.Groups()
	if cfg.OnDone != "auto" || len(g) != 2 || len(g[1]) != 2 || g[1][1].Name != "tests" || g[0][0].Model != "opus" ||
		cfg.Checks != nil || cfg.ReadGuard.MinLines != 500 {
		t.Fatalf("%+v", cfg)
	}
	// No steps means none, not the default pipeline.
	pc.Steps = nil
	if err := d.SaveProjectSettings(repo, pc); err != nil {
		t.Fatal(err)
	}
	if cfg, _ := d.Store.Load(repo); len(cfg.Groups()) != 0 {
		t.Fatalf("%+v", cfg.Groups())
	}
	if err := d.ResetProjectSettings(repo); err != nil || d.Store.Exists(repo) {
		t.Fatal("reset failed", err)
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

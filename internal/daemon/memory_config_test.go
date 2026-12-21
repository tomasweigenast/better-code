package daemon

import (
	"io"
	"log/slog"
	"testing"

	"github.com/tomasweigenast/better-code/internal/globalcfg"
)

// POST /api/memory/config validates its body and saves only what it names.
func TestMemoryConfigValidatesAndSaves(t *testing.T) {
	t.Setenv("BC_HOME", t.TempDir())
	d := New(slog.New(slog.NewTextHandler(io.Discard, nil)))
	d.memoryInit()

	bad := []string{``, `{"nope": 1}`, `{"model": "bad model!"}`, `{"backend": "no-such-backend"}`, `[]`}
	for _, b := range bad {
		if _, err := d.MemoryConfig([]byte(b)); err == nil {
			t.Fatalf("accepted %s", b)
		}
	}
	st, err := d.MemoryConfig([]byte(`{"extract": false, "model": "haiku"}`))
	if err != nil {
		t.Fatal(err)
	}
	if st.Extract || st.Model != "haiku" || st.Enabled {
		t.Fatalf("status = %+v", st)
	}
	cfg, err := globalcfg.Load()
	if err != nil {
		t.Fatal(err)
	}
	if cfg.Memory == nil || cfg.Memory.Extract || cfg.Memory.Model != "haiku" || cfg.Memory.Enabled {
		t.Fatalf("saved config = %+v", cfg.Memory)
	}
	// a field left out keeps its value
	if _, err := d.MemoryConfig([]byte(`{"llm_recall": false}`)); err != nil {
		t.Fatal(err)
	}
	cfg, _ = globalcfg.Load()
	if cfg.Memory.Extract || cfg.Memory.Model != "haiku" || cfg.Memory.LLMRecall {
		t.Fatalf("partial update lost values: %+v", cfg.Memory)
	}
}

func TestRecallModelFollowsBackend(t *testing.T) {
	if got := recallModel(globalcfg.Memory{Backend: "claude", Model: "sonnet"}); got != "sonnet" {
		t.Fatalf("claude backend: %q", got)
	}
	if got := recallModel(globalcfg.Memory{Backend: "codex", Model: "gpt-5"}); got != "haiku" {
		t.Fatalf("other backend must not send its model to claude: %q", got)
	}
}

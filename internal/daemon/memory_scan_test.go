package daemon

import (
	"context"
	"os"
	"path/filepath"
	"strings"
	"testing"
	"time"

	"github.com/tomasweigenast/better-code/internal/globalcfg"
	"github.com/tomasweigenast/better-code/internal/memory"
)

// `bc memory scan` runs one tracked agent per project, with the focus in its
// brief, and is refused while memory is off.
func TestMemoryScan(t *testing.T) {
	t.Setenv("BC_HOME", t.TempDir())
	bin := t.TempDir()
	in := filepath.Join(bin, "stdin")
	gate := filepath.Join(bin, "gate")
	script := "#!/bin/sh\ncat > " + in + ".tmp\necho \"$@\" >> " + in + ".tmp\nmv " + in + ".tmp " + in +
		"\nwhile [ ! -f " + gate + " ]; do sleep 0.02; done\necho '{\"type\":\"result\",\"subtype\":\"success\",\"result\":\"listo\"}'\n"
	if err := os.WriteFile(filepath.Join(bin, "claude"), []byte(script), 0o755); err != nil {
		t.Fatal(err)
	}
	t.Setenv("PATH", bin+":"+os.Getenv("PATH"))
	d := newTestDaemon(t, filepath.Join(bin, "claude"))
	d.memoryInit()
	proj, err := memoryProject(t.TempDir())
	if err != nil {
		t.Fatal(err)
	}
	scan := func() error {
		_, err := d.memoryAction(context.Background(), proj, "scan", memoryDraftArgs{Focus: "auth"}, memory.Provenance{}, memory.Provenance{})
		return err
	}
	if err := scan(); err == nil {
		t.Fatal("scan ran with memory off")
	}
	cfg, err := globalcfg.Load()
	if err != nil {
		t.Fatal(err)
	}
	m := cfg.MemorySettings()
	m.Enabled = true
	cfg.Memory = &m
	if err := globalcfg.Save(cfg); err != nil {
		t.Fatal(err)
	}
	if err := scan(); err != nil {
		t.Fatal(err)
	}
	if err := scan(); err == nil || !strings.Contains(err.Error(), "already") {
		t.Fatalf("second scan: %v", err)
	}
	until := func(what string, ok func() bool) {
		t.Helper()
		for i := 0; i < 250; i++ {
			if ok() {
				return
			}
			time.Sleep(20 * time.Millisecond)
		}
		t.Fatal("timeout: " + what)
	}
	until("agent input", func() bool { _, err := os.Stat(in); return err == nil })
	b, _ := os.ReadFile(in)
	for _, want := range []string{"Enfocate en: auth", "bc memory propose", "sonnet"} {
		if !strings.Contains(string(b), want) {
			t.Fatalf("agent input lacks %q:\n%s", want, b)
		}
	}
	l := d.DelegationList()
	if len(l) != 1 || l[0].Role != memoryScanRole || !l[0].Running || l[0].Dir != proj.Root {
		t.Fatalf("delegations = %+v", l)
	}
	if err := os.WriteFile(gate, nil, 0o600); err != nil {
		t.Fatal(err)
	}
	until("scan end", func() bool { _, busy := d.memScans.Load(proj.Key); return !busy })
	if l := d.DelegationList(); l[0].Running || !l[0].OK {
		t.Fatalf("ended = %+v", l[0])
	}
}

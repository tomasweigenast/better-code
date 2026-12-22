//go:build live

package daemon

// Live check of the extraction path of a headless run (opt-in, real claude):
//
//	BC_LIVE_EXTRACT=1 BC_LIVE_TRANSCRIPT=<file> BC_BIN_DIR=<dir with a bc binary> \
//	  go test -tags live -run TestLiveExtraction -count=1 -timeout 15m -v ./internal/daemon/
//
// The run goes through delegateAgent (the production path of plan stages and
// workflow delegations); its output is the invented transcript, and the
// memory role proposes memories from it. BC_HOME is a temporary directory.

import (
	"context"
	"log/slog"
	"os"
	"os/exec"
	"path/filepath"
	"strings"
	"testing"
	"time"

	"github.com/tomasweigenast/better-code/internal/ipc"
	"github.com/tomasweigenast/better-code/internal/workflow"
)

func TestLiveExtraction(t *testing.T) {
	if os.Getenv("BC_LIVE_EXTRACT") != "1" {
		t.Skip("set BC_LIVE_EXTRACT=1 (opt-in: real claude)")
	}
	tr, err := os.ReadFile(os.Getenv("BC_LIVE_TRANSCRIPT"))
	if err != nil {
		t.Fatal(err)
	}
	home, err := os.MkdirTemp("/tmp", "bcx.")
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { os.RemoveAll(home) })
	t.Setenv("BC_HOME", home)
	if dir := os.Getenv("BC_BIN_DIR"); dir != "" {
		// the memory role calls `bc memory propose` from PATH: use this build
		t.Setenv("PATH", dir+string(os.PathListSeparator)+os.Getenv("PATH"))
	}
	repo := filepath.Join(home, "repo")
	if err := os.MkdirAll(repo, 0o755); err != nil {
		t.Fatal(err)
	}
	for _, args := range [][]string{{"init", "-q"}, {"config", "user.email", "t@example.com"}, {"config", "user.name", "t"}} {
		cmd := exec.Command("git", args...)
		cmd.Dir = repo
		if out, err := cmd.CombinedOutput(); err != nil {
			t.Fatalf("git %v: %v %s", args, err, out)
		}
	}
	d := New(slog.New(slog.NewTextHandler(os.Stderr, &slog.HandlerOptions{Level: slog.LevelWarn})))
	d.memoryInit()
	// the memory role reaches the daemon through `bc memory propose`: serve the socket
	ln, err := Listen(ipc.SocketPath())
	if err != nil {
		t.Fatal(err)
	}
	defer ln.Close()
	go d.Serve(ln)
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	d.runCtx = ctx
	if _, err := d.MemoryEnable(ctx); err != nil {
		t.Fatalf("enable: %v", err)
	}
	defer d.memoryStop()

	brief := "Imprimí exactamente el texto que sigue entre <<< y >>>, sin cambios, sin comentarios y sin modificar archivos.\n<<<\n" +
		strings.TrimSpace(string(tr)) + "\n>>>"
	start := time.Now()
	out, err := d.delegateAgent(ctx, workflow.Delegation{Role: "review", Brief: brief, Dir: repo, Project: repo, Name: "live-extract"})
	if err != nil {
		t.Fatalf("delegate: %v", err)
	}
	t.Logf("delegate done in %s (%d bytes of output)", time.Since(start).Round(time.Second), len(out))

	proj, err := memoryProject(repo)
	if err != nil {
		t.Fatal(err)
	}
	// Extraction runs in the background: wait for the first proposal, then
	// give the extractor a little longer to finish the others.
	deadline := time.Now().Add(6 * time.Minute)
	for time.Now().Before(deadline) {
		if props, _ := d.Memory.ListProposals(proj, "pending"); len(props) > 0 {
			time.Sleep(20 * time.Second)
			break
		}
		time.Sleep(2 * time.Second)
	}
	props, _ := d.Memory.ListProposals(proj, "pending")
	for _, p := range props {
		t.Logf("PROPOSAL %s | %s/%s | author=%s | topic=%q\n%s", p.ID, p.Type, p.Title, p.Source.Author, p.TopicKey, p.Content)
	}
	if len(props) == 0 {
		t.Fatal("no proposals from the finished run")
	}
}

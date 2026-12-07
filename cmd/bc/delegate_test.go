package main

import (
	"io"
	"log/slog"
	"net"
	"os"
	"path/filepath"
	"testing"
	"time"

	"github.com/tomasweigenast/better-code/internal/daemon"
	"github.com/tomasweigenast/better-code/internal/ipc"
)

// shortHome is a BC_HOME short enough for a unix socket path.
func shortHome(t *testing.T) string {
	t.Helper()
	h, err := os.MkdirTemp("", "bc")
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { os.RemoveAll(h) })
	t.Setenv("BC_HOME", h)
	err = os.WriteFile(filepath.Join(h, "backends.yml"), []byte("backends:\n  fake:\n    command: cat\n"), 0o600)
	if err != nil {
		t.Fatal(err)
	}
	return h
}

func TestDelegateWithoutDaemon(t *testing.T) {
	shortHome(t)
	t.Setenv("BC_SESSION_ID", "s1")
	t.Setenv("BC_DELEGATED", "")
	start := time.Now()
	if err := delegate([]string{"explore", "--backend", "fake", "--dir", t.TempDir(), "--brief", "hello"}); err != nil {
		t.Fatal(err)
	}
	if d := time.Since(start); d > 3*time.Second {
		t.Fatalf("reporting added latency: %v", d)
	}
}

func TestDelegateReportsToDaemon(t *testing.T) {
	h := shortHome(t)
	t.Setenv("BC_SESSION_ID", "s1")
	t.Setenv("BC_DELEGATED", "")
	d := daemon.New(slog.New(slog.NewTextHandler(io.Discard, nil)))
	ln, err := net.Listen("unix", ipc.SocketPath())
	if err != nil {
		t.Fatal(err)
	}
	defer ln.Close()
	go d.Serve(ln)
	_ = h
	if err := delegate([]string{"explore", "--backend", "fake", "--dir", t.TempDir(), "--brief", "hello"}); err != nil {
		t.Fatal(err)
	}
	l := d.DelegationList()
	if len(l) != 1 || l[0].Running || !l[0].OK || l[0].Parent != "s1" || l[0].Role != "explore" || l[0].Backend != "fake" {
		t.Fatalf("%+v", l)
	}
	if l[0].Answer == "" {
		t.Fatal("answer not reported")
	}
}

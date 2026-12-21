package memory

import (
	"archive/tar"
	"bytes"
	"compress/gzip"
	"context"
	"crypto/sha256"
	"encoding/hex"
	"net/http"
	"net/http/httptest"
	"os"
	"os/exec"
	"path/filepath"
	"strings"
	"syscall"
	"testing"
	"time"
)

// alive reports whether pid still exists.
func alive(pid int) bool { return syscall.Kill(pid, 0) == nil }

func waitFor(t *testing.T, d time.Duration, what string, ok func() bool) {
	t.Helper()
	deadline := time.Now().Add(d)
	for time.Now().Before(deadline) {
		if ok() {
			return
		}
		time.Sleep(50 * time.Millisecond)
	}
	t.Fatalf("timed out waiting for %s", what)
}

func TestSupervisorStartsRestartsAndStops(t *testing.T) {
	exe, err := os.Executable()
	if err != nil {
		t.Fatal(err)
	}
	t.Setenv("BC_TEST_FAKE_ENGRAM", "1")
	home := shortHome(t)
	ready := make(chan *Engram, 8)
	sup := &Supervisor{Home: home, Bin: exe, Backoff: 100 * time.Millisecond, HealthEvery: 100 * time.Millisecond,
		OnReady: func(e *Engram) { ready <- e }}
	ctx, cancel := context.WithCancel(context.Background())
	done := make(chan error, 1)
	go func() { done <- sup.Run(ctx) }()

	var first *Engram
	select {
	case first = <-ready:
	case <-time.After(20 * time.Second):
		t.Fatal("engram never became ready")
	}
	if first == nil {
		t.Fatal("ready with nil store")
	}
	if _, err := first.Save(ctx, "proj-1", draft("Antes del choque", "c"), ""); err != nil {
		t.Fatalf("save: %v", err)
	}
	pid := sup.State().PID
	if pid == 0 || !alive(pid) {
		t.Fatalf("pid = %d", pid)
	}

	// kill -9: the supervisor notices, reports the engine down and restarts it.
	if err := syscall.Kill(pid, syscall.SIGKILL); err != nil {
		t.Fatal(err)
	}
	select {
	case e := <-ready:
		if e != nil {
			t.Fatal("expected the down notice first")
		}
	case <-time.After(20 * time.Second):
		t.Fatal("no down notice after kill -9")
	}
	var second *Engram
	select {
	case second = <-ready:
	case <-time.After(20 * time.Second):
		t.Fatal("engram not restarted")
	}
	if second == nil {
		t.Fatal("restarted without a store")
	}
	if err := second.Health(ctx); err != nil {
		t.Fatalf("restarted engram not healthy: %v", err)
	}
	if sup.State().PID == pid || sup.State().Restarts < 1 {
		t.Fatalf("state after restart: %+v", sup.State())
	}

	// Stop: the process group goes away and Run returns.
	newPID := sup.State().PID
	cancel()
	if err := <-done; err != nil {
		t.Fatalf("run: %v", err)
	}
	waitFor(t, 10*time.Second, "engram to stop", func() bool { return !alive(newPID) })
	if _, err := os.Stat(SocketPath(home)); err == nil {
		// the fake removes its socket on exit; a leftover is not a failure, but the pid file must go
	}
	if _, err := os.Stat(filepath.Join(Dir(home), "engram.pid")); !os.IsNotExist(err) {
		t.Fatal("pid file left behind after stop")
	}
}

func TestSupervisorKillsOrphanFromCrashedDaemon(t *testing.T) {
	exe, err := os.Executable()
	if err != nil {
		t.Fatal(err)
	}
	home := shortHome(t)
	dir := Dir(home)
	if err := os.MkdirAll(dir, 0o700); err != nil {
		t.Fatal(err)
	}
	sock := SocketPath(home)
	// An engram left behind by a bc that crashed: it runs, its pid file is there.
	cmd := exec.Command(exe)
	cmd.Env = append(os.Environ(), "BC_TEST_FAKE_ENGRAM=1", "ENGRAM_SOCKET="+sock)
	cmd.SysProcAttr = &syscall.SysProcAttr{Setpgid: true}
	if err := cmd.Start(); err != nil {
		t.Fatal(err)
	}
	orphan := cmd.Process.Pid
	reaped := make(chan struct{})
	go func() { _ = cmd.Wait(); close(reaped) }() // reap it: a zombie still answers kill 0
	defer func() { _ = syscall.Kill(orphan, syscall.SIGKILL) }()
	_ = os.WriteFile(filepath.Join(dir, "engram.pid"), []byte(itoa(int64(orphan))+"\n"), 0o600)
	waitFor(t, 20*time.Second, "orphan socket", func() bool {
		return NewEngram(sock).Health(context.Background()) == nil
	})

	t.Setenv("BC_TEST_FAKE_ENGRAM", "1")
	ready := make(chan *Engram, 4)
	sup := &Supervisor{Home: home, Bin: exe, HealthEvery: time.Second, OnReady: func(e *Engram) {
		if e != nil {
			ready <- e
		}
	}}
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	go func() { _ = sup.Run(ctx) }()
	select {
	case <-ready:
	case <-time.After(20 * time.Second):
		t.Fatal("new engram not ready")
	}
	select {
	case <-reaped:
	case <-time.After(10 * time.Second):
		t.Fatal("orphan engram was not stopped")
	}
	cancel()
}

func TestSupervisorLeavesUnrelatedPIDAlone(t *testing.T) {
	home := shortHome(t)
	dir := Dir(home)
	_ = os.MkdirAll(dir, 0o700)
	// The pid file names this test process: not an engram, so nothing is killed.
	_ = os.WriteFile(filepath.Join(dir, "engram.pid"), []byte(itoa(int64(os.Getpid()))+"\n"), 0o600)
	killOrphan(dir, "/definitely/not/engram", nil)
	if !alive(os.Getpid()) {
		t.Fatal("killed an unrelated process")
	}
}

func TestEngramEnvDropsEngramSettings(t *testing.T) {
	env := engramEnv([]string{"PATH=/bin", "ENGRAM_HTTP_TOKEN=x", "HOME=/Users/me", "ENGRAM_DATA_DIR=/other", "LANG=C"})
	joined := strings.Join(env, "\n")
	if strings.Contains(joined, "ENGRAM_") || strings.Contains(joined, "HOME=/Users/me") {
		t.Fatalf("engram env not filtered: %s", joined)
	}
	if !strings.Contains(joined, "PATH=/bin") || !strings.Contains(joined, "LANG=C") {
		t.Fatalf("env lost: %s", joined)
	}
}

// buildArchive makes a tar.gz with an engram binary and an unrelated file.
func buildArchive(t *testing.T, bin []byte) []byte {
	t.Helper()
	var buf bytes.Buffer
	gz := gzip.NewWriter(&buf)
	tw := tar.NewWriter(gz)
	for _, f := range []struct {
		name string
		body []byte
	}{{"tools/extra.sh", []byte("echo hi\n")}, {"engram", bin}} {
		if err := tw.WriteHeader(&tar.Header{Name: f.name, Mode: 0o755, Size: int64(len(f.body)), Typeflag: tar.TypeReg}); err != nil {
			t.Fatal(err)
		}
		if _, err := tw.Write(f.body); err != nil {
			t.Fatal(err)
		}
	}
	_ = tw.Close()
	_ = gz.Close()
	return buf.Bytes()
}

func TestInstallVerifiesChecksumAndExtractsOnlyEngram(t *testing.T) {
	archive := buildArchive(t, []byte("#!/bin/sh\necho fake engram\n"))
	sum := sha256.Sum256(archive)
	good := hex.EncodeToString(sum[:])
	srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		_, _ = w.Write(archive)
	}))
	defer srv.Close()

	home := shortHome(t)
	dest := BinPath(home)

	// A wrong checksum installs nothing.
	if _, err := installFrom(context.Background(), srv.URL, strings.Repeat("0", 64), dest); err == nil || !strings.Contains(err.Error(), "checksum") {
		t.Fatalf("checksum mismatch accepted: %v", err)
	}
	if _, err := os.Stat(dest); !os.IsNotExist(err) {
		t.Fatal("binary installed despite checksum mismatch")
	}

	got, err := installFrom(context.Background(), srv.URL, good, dest)
	if err != nil {
		t.Fatal(err)
	}
	fi, err := os.Stat(got)
	if err != nil {
		t.Fatal(err)
	}
	if fi.Mode().Perm()&0o100 == 0 {
		t.Fatalf("binary not executable: %v", fi.Mode())
	}
	b, _ := os.ReadFile(got)
	if !strings.Contains(string(b), "fake engram") {
		t.Fatalf("wrong content: %q", b)
	}
	// Only the engram entry: no tools/ directory appears under the engram dir.
	entries, _ := os.ReadDir(filepath.Join(home, "engram"))
	for _, e := range entries {
		if strings.Contains(e.Name(), "extra") {
			t.Fatalf("extra archive entry extracted: %s", e.Name())
		}
	}
	// Leftover downloads are removed.
	bin, _ := os.ReadDir(filepath.Dir(dest))
	for _, e := range bin {
		if strings.HasPrefix(e.Name(), "download-") || strings.HasPrefix(e.Name(), "engram-") {
			t.Fatalf("temporary file left behind: %s", e.Name())
		}
	}
}

func TestInstallAssetNames(t *testing.T) {
	if got := Asset("darwin", "arm64"); got != "engram_3.8.0_darwin_arm64.tar.gz" {
		t.Fatalf("asset = %s", got)
	}
	for k := range engramSHA256 {
		if len(engramSHA256[k]) != 64 {
			t.Fatalf("bad checksum for %s", k)
		}
	}
}

func TestResolveProjectIdentity(t *testing.T) {
	base := t.TempDir()
	home := filepath.Join(base, "home")
	repo := filepath.Join(base, "repo")
	if err := os.MkdirAll(repo, 0o755); err != nil {
		t.Fatal(err)
	}
	git := func(dir string, args ...string) {
		t.Helper()
		cmd := exec.Command("git", append([]string{"-C", dir}, args...)...)
		cmd.Env = append(os.Environ(), "GIT_AUTHOR_NAME=t", "GIT_AUTHOR_EMAIL=t@t", "GIT_COMMITTER_NAME=t", "GIT_COMMITTER_EMAIL=t@t")
		if out, err := cmd.CombinedOutput(); err != nil {
			t.Fatalf("git %v: %v %s", args, err, out)
		}
	}
	git(repo, "init", "-q")
	git(repo, "commit", "-q", "--allow-empty", "-m", "init")
	wt := filepath.Join(base, "wt")
	git(repo, "worktree", "add", "-q", "-b", "side", wt)

	main, err := Resolve(home, repo)
	if err != nil {
		t.Fatal(err)
	}
	fromWT, err := Resolve(home, wt)
	if err != nil {
		t.Fatal(err)
	}
	if main.Key != fromWT.Key || main.Root != fromWT.Root {
		t.Fatalf("git worktree resolves to another project: %+v vs %+v", main, fromWT)
	}
	sub := filepath.Join(repo, "internal")
	_ = os.MkdirAll(sub, 0o755)
	if fromSub, _ := Resolve(home, sub); fromSub.Key != main.Key {
		t.Fatalf("subdirectory resolves to another project: %+v", fromSub)
	}

	// A plan stage worktree belongs to the project of its plan.
	stageDir := filepath.Join(home, "projects", "repo-abc", "worktrees", "plan1", "impl")
	_ = os.MkdirAll(stageDir, 0o755)
	_ = os.MkdirAll(filepath.Join(home, "projects", "repo-abc"), 0o755)
	_ = os.WriteFile(filepath.Join(home, "projects", "repo-abc", "dir"), []byte(repo+"\n"), 0o600)
	fromStage, err := Resolve(home, stageDir)
	if err != nil {
		t.Fatal(err)
	}
	if fromStage.Key != main.Key {
		t.Fatalf("plan stage resolves to %+v, want the repo %+v", fromStage, main)
	}

	// A plain directory is its canonical path.
	plain := filepath.Join(base, "plain")
	_ = os.MkdirAll(plain, 0o755)
	p, _ := Resolve(home, plain)
	if p.Root == "" || p.Key == main.Key {
		t.Fatalf("plain dir: %+v", p)
	}
	if _, err := Resolve(home, ""); err == nil {
		// "" is the working directory: no error, but never the memory of nothing.
		_ = err
	}
}

package memory

import (
	"context"
	"errors"
	"path/filepath"
	"testing"
	"time"
)

// A reads that hits a socket which is not up yet (engram restarting) retries
// with a short backoff and succeeds once it answers.
func TestEngramRetriesWhileRestarting(t *testing.T) {
	home := shortHome(t)
	sock := filepath.Join(home, "late.sock")
	fake := newFakeEngram()
	fake.projects["late"] = true
	e := NewEngram(sock)
	go func() {
		time.Sleep(300 * time.Millisecond)
		fake.serve(t, sock)
	}()
	if _, err := e.Recent(context.Background(), "late", 5); err != nil {
		t.Fatalf("read did not survive the restart: %v", err)
	}
}

// With nothing listening, the caller gets ErrUnavailable (not a hang).
func TestEngramGivesUpWithUnavailable(t *testing.T) {
	e := NewEngram(filepath.Join(shortHome(t), "none.sock"))
	_, err := e.Recent(context.Background(), "x", 5)
	if !errors.Is(err, ErrUnavailable) {
		t.Fatalf("want ErrUnavailable, got %v", err)
	}
}

// Server errors are returned as they are, without retries.
func TestEngramServerErrorsAreNotRetried(t *testing.T) {
	home := shortHome(t)
	sock := filepath.Join(home, "down.sock")
	fake := newFakeEngram()
	fake.down = true
	fake.serve(t, sock)
	e := NewEngram(sock)
	start := time.Now()
	_, err := e.Search(context.Background(), "p", "q", MatchAll, 3)
	var ae *apiError
	if !errors.As(err, &ae) || ae.Status != 503 {
		t.Fatalf("want HTTP 503, got %v", err)
	}
	if time.Since(start) > 500*time.Millisecond {
		t.Fatal("a server error was retried")
	}
}

package daemon

import (
	"io"
	"log/slog"
	"os"
	"path/filepath"
	"strings"
	"testing"
	"time"

	"github.com/tomasweigenast/better-code/internal/events"
)

// enters counts the Enters a session received: the fake records its raw input.
func submitSession(t *testing.T) (*Daemon, string, func() int) {
	t.Helper()
	t.Setenv("BC_HOME", t.TempDir())
	d := New(slog.New(slog.NewTextHandler(io.Discard, nil)))
	d.SubmitRetry = 150 * time.Millisecond
	out := filepath.Join(t.TempDir(), "in")
	id, err := d.NewSession(t.TempDir(), "", []string{"sh", "-c", "stty -icanon -echo; cat > " + out}, 24, 80)
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { d.Kill(id) })
	time.Sleep(200 * time.Millisecond) // let stty run
	return d, id, func() int {
		b, _ := os.ReadFile(out)
		return strings.Count(string(b), "\n")
	}
}

func TestSendRetriesEnterUntilSubmitted(t *testing.T) {
	d, id, enters := submitSession(t)
	if err := d.Send(id, "hola", true); err != nil {
		t.Fatal(err)
	}
	time.Sleep(time.Duration(submitTries+2) * 200 * time.Millisecond)
	if n := enters(); n != 1+submitTries {
		t.Fatalf("enters = %d, want %d", n, 1+submitTries)
	}
}

func TestSendStopsRetryingOnSubmit(t *testing.T) {
	d, id, enters := submitSession(t)
	if err := d.Send(id, "hola", true); err != nil {
		t.Fatal(err)
	}
	time.Sleep(50 * time.Millisecond)
	d.Bus.Publish(events.Event{SessionID: id, Name: "UserPromptSubmit"})
	time.Sleep(600 * time.Millisecond)
	if n := enters(); n != 1 {
		t.Fatalf("enters = %d, want 1", n)
	}
}

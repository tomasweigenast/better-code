package session

import (
	"bytes"
	"strings"
	"testing"
	"time"
)

func TestRingKeepsTail(t *testing.T) {
	r := NewRing(4)
	r.Write([]byte("abc"))
	r.Write([]byte("def"))
	if got := string(r.Snapshot()); got != "cdef" {
		t.Fatalf("got %q", got)
	}
}

func TestSessionEchoAndReplay(t *testing.T) {
	s, err := Start("t1", t.TempDir(), []string{"cat"}, nil, 24, 80)
	if err != nil {
		t.Fatal(err)
	}
	defer s.Kill()
	_, out, cancel := s.Subscribe()
	defer cancel()
	if err := s.Paste("hello", true); err != nil {
		t.Fatal(err)
	}
	var seen bytes.Buffer
	deadline := time.After(3 * time.Second)
	for !strings.Contains(seen.String(), "hello") {
		select {
		case c := <-out:
			seen.Write(c)
		case <-deadline:
			t.Fatalf("no echo, saw %q", seen.String())
		}
	}
	// late subscriber gets the backlog
	backlog, _, cancel2 := s.Subscribe()
	defer cancel2()
	if !strings.Contains(string(backlog), "hello") {
		t.Fatalf("backlog missing output: %q", backlog)
	}
}

func TestSessionExit(t *testing.T) {
	s, err := Start("t2", t.TempDir(), []string{"sh", "-c", "exit 3"}, nil, 24, 80)
	if err != nil {
		t.Fatal(err)
	}
	select {
	case <-s.Done():
	case <-time.After(3 * time.Second):
		t.Fatal("did not exit")
	}
	if i := s.Info(); i.Running || i.Exit != 3 {
		t.Fatalf("info %+v", i)
	}
}

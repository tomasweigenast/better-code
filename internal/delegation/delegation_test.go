package delegation

import (
	"encoding/json"
	"fmt"
	"testing"
	"time"

	"github.com/tomasweigenast/better-code/internal/events"
)

func ev(name string, v any) events.Event {
	b, _ := json.Marshal(v)
	return events.Event{Name: name, Payload: b}
}

func start(id string) events.Event {
	return ev(EventName, Notice{Action: "start", Info: Info{ID: id, Role: "explore", Backend: "x", Parent: "s1"}})
}

func end(id string, ok bool) events.Event {
	return ev(EventName, Notice{Action: "end", Info: Info{ID: id, OK: ok, Answer: "done"}})
}

func TestLifecycle(t *testing.T) {
	r := NewRegistry()
	r.Apply(start("a"))
	backlog, live, cancel, ok := r.Attach("a")
	if !ok || len(backlog) != 0 {
		t.Fatal("attach", ok, backlog)
	}
	defer cancel()
	r.Apply(ev(OutputEvent, Chunk{ID: "a", Data: "hello"}))
	if got := string(<-live); got != "hello" {
		t.Fatalf("chunk %q", got)
	}
	l := r.List()
	if len(l) != 1 || !l[0].Running || l[0].Output != 5 || l[0].Parent != "s1" {
		t.Fatalf("list %+v", l)
	}
	r.Apply(end("a", true))
	if _, open := <-live; open {
		t.Fatal("live not closed on end")
	}
	l = r.List()
	if l[0].Running || !l[0].OK || l[0].Answer != "done" {
		t.Fatalf("ended %+v", l[0])
	}
	backlog, live, _, _ = r.Attach("a")
	if string(backlog) != "hello" {
		t.Fatalf("backlog %q", backlog)
	}
	if _, open := <-live; open {
		t.Fatal("finished attach must be closed")
	}
}

func TestCapAndBuffer(t *testing.T) {
	r := NewRegistry()
	base := time.Now()
	r.now = func() time.Time { base = base.Add(time.Second); return base }
	r.Apply(start("running"))
	for i := 0; i < RecentMax+10; i++ {
		id := fmt.Sprint("d", i)
		r.Apply(start(id))
		r.Apply(end(id, true))
	}
	l := r.List()
	if len(l) != RecentMax+1 {
		t.Fatalf("kept %d", len(l))
	}
	if _, _, _, ok := r.Attach("d0"); ok {
		t.Fatal("oldest finished should be evicted")
	}
	if _, _, _, ok := r.Attach("running"); !ok {
		t.Fatal("running must be kept")
	}
	big := make([]byte, BufferMax+100)
	r.Apply(ev(OutputEvent, Chunk{ID: "running", Data: string(big)}))
	backlog, _, _, _ := r.Attach("running")
	if len(backlog) != BufferMax {
		t.Fatalf("buffer %d", len(backlog))
	}
}

func TestStaleExpires(t *testing.T) {
	r := NewRegistry()
	base := time.Now()
	r.now = func() time.Time { return base }
	r.Apply(start("a"))
	base = base.Add(StaleAfter + time.Minute)
	if l := r.List(); l[0].Running || l[0].Error == "" {
		t.Fatalf("%+v", l[0])
	}
}

func TestTruncate(t *testing.T) {
	if got := Truncate("héllo", 2); got != "h…" {
		t.Fatal(got)
	}
	if Truncate("ab", 5) != "ab" {
		t.Fatal()
	}
}

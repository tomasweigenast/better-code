package ask

import (
	"context"
	"errors"
	"testing"
	"time"
)

func TestAskAnswerWait(t *testing.T) {
	r := New()
	var changes []Question
	r.OnChange = func(q Question) { changes = append(changes, q) }
	q := r.Ask(Question{Plan: "p", Stage: "s", Text: " ¿A o B? "})
	if q.ID == "" || q.Text != "¿A o B?" || !q.Pending() {
		t.Fatalf("%+v", q)
	}
	got := make(chan string, 1)
	go func() {
		a, _ := r.Wait(context.Background(), q.ID)
		got <- a
	}()
	if _, err := r.Answer(q.ID, " "); err == nil {
		t.Fatal("empty answer must fail")
	}
	if _, err := r.Answer(q.ID, "A"); err != nil {
		t.Fatal(err)
	}
	select {
	case a := <-got:
		if a != "A" {
			t.Fatal(a)
		}
	case <-time.After(time.Second):
		t.Fatal("Wait did not return")
	}
	// A late waiter (reconnecting `bc ask --wait`) gets the answer right away.
	if a, err := r.Wait(context.Background(), q.ID); err != nil || a != "A" {
		t.Fatal(a, err)
	}
	if _, err := r.Answer(q.ID, "B"); err == nil {
		t.Fatal("answering twice must fail")
	}
	if len(r.Pending()) != 0 || len(changes) != 2 {
		t.Fatalf("pending=%v changes=%d", r.Pending(), len(changes))
	}
}

func TestCancelAndFind(t *testing.T) {
	r := New()
	a := r.Ask(Question{Plan: "p", Stage: "s", Text: "uno"})
	b := r.Ask(Question{Session: "x", Text: "dos"})
	if q, ok := r.Find(func(q Question) bool { return q.Plan == "p" && q.Stage == "s" }); !ok || q.ID != a.ID {
		t.Fatal(q, ok)
	}
	r.Cancel(func(q Question) bool { return q.Plan == "p" })
	if _, err := r.Wait(context.Background(), a.ID); !errors.Is(err, ErrCancelled) {
		t.Fatal(err)
	}
	if p := r.Pending(); len(p) != 1 || p[0].ID != b.ID {
		t.Fatal(p)
	}
	ctx, cancel := context.WithTimeout(context.Background(), 20*time.Millisecond)
	defer cancel()
	if _, err := r.Wait(ctx, b.ID); !errors.Is(err, context.DeadlineExceeded) {
		t.Fatal(err)
	}
}

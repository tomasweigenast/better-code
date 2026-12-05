package events

import (
	"encoding/json"
	"testing"
	"time"
)

func TestBusAndField(t *testing.T) {
	b := NewBus()
	ch, cancel := b.Subscribe()
	defer cancel()
	b.Publish(Event{Name: "Stop", Payload: json.RawMessage(`{"last_assistant_message":"done"}`)})
	select {
	case e := <-ch:
		if e.Field("last_assistant_message") != "done" || e.Field("nope") != "" {
			t.Fatalf("bad field: %+v", e)
		}
	case <-time.After(time.Second):
		t.Fatal("no event")
	}
}

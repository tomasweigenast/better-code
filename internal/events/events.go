// Package events is the in-daemon bus for structured events from Claude hooks.
package events

import (
	"encoding/json"
	"sync"
	"time"
)

type Event struct {
	Time      time.Time       `json:"time"`
	SessionID string          `json:"session_id"` // bc session id
	Name      string          `json:"name"`       // hook_event_name
	Payload   json.RawMessage `json:"payload"`
}

// Field extracts a top-level string field from the payload.
func (e Event) Field(key string) string {
	var m map[string]any
	if json.Unmarshal(e.Payload, &m) != nil {
		return ""
	}
	s, _ := m[key].(string)
	return s
}

type Bus struct {
	mu   sync.Mutex
	subs map[chan Event]struct{}
}

func NewBus() *Bus { return &Bus{subs: map[chan Event]struct{}{}} }

func (b *Bus) Subscribe() (<-chan Event, func()) {
	ch := make(chan Event, 64)
	b.mu.Lock()
	b.subs[ch] = struct{}{}
	b.mu.Unlock()
	return ch, func() {
		b.mu.Lock()
		if _, ok := b.subs[ch]; ok {
			delete(b.subs, ch)
			close(ch)
		}
		b.mu.Unlock()
	}
}

func (b *Bus) Publish(e Event) {
	b.mu.Lock()
	defer b.mu.Unlock()
	for ch := range b.subs {
		select {
		case ch <- e:
		default:
		}
	}
}

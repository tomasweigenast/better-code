// Package session owns Claude Code processes running inside a PTY.
package session

import "sync"

// Ring is a fixed-capacity byte buffer that keeps the most recent output so
// late attachers can replay what they missed.
type Ring struct {
	mu   sync.Mutex
	buf  []byte
	size int
}

func NewRing(size int) *Ring { return &Ring{size: size} }

func (r *Ring) Write(p []byte) {
	r.mu.Lock()
	defer r.mu.Unlock()
	r.buf = append(r.buf, p...)
	if len(r.buf) > r.size {
		r.buf = append([]byte(nil), r.buf[len(r.buf)-r.size:]...)
	}
}

// Snapshot returns a copy of the buffered bytes.
func (r *Ring) Snapshot() []byte {
	r.mu.Lock()
	defer r.mu.Unlock()
	return append([]byte(nil), r.buf...)
}

package daemon

import (
	"crypto/rand"
	"encoding/json"
	"fmt"
	"os"
	"path/filepath"
	"sort"
	"time"

	"github.com/tomasweigenast/better-code/internal/ipc"
	"github.com/tomasweigenast/better-code/internal/plan"
)

// savedSession is an interactive claude session recorded in sessions.json so
// that a restarted daemon can bring it back with `claude --resume`.
type savedSession struct {
	ID       string    `json:"id"`
	Name     string    `json:"name,omitempty"`
	Dir      string    `json:"dir"`
	ClaudeID string    `json:"claude_id"`
	Rows     uint16    `json:"rows,omitempty"`
	Cols     uint16    `json:"cols,omitempty"`
	Started  time.Time `json:"started"`
}

func sessionsPath() string { return filepath.Join(ipc.Home(), "sessions.json") }

// newUUID returns a random (v4) UUID, the format claude --session-id wants.
func newUUID() string {
	b := make([]byte, 16)
	_, _ = rand.Read(b)
	b[6] = b[6]&0x0f | 0x40
	b[8] = b[8]&0x3f | 0x80
	return fmt.Sprintf("%x-%x-%x-%x-%x", b[0:4], b[4:6], b[6:8], b[8:10], b[10:])
}

// loadSaved reads sessions.json (missing file: none).
func loadSaved() ([]savedSession, error) {
	b, err := os.ReadFile(sessionsPath())
	if os.IsNotExist(err) {
		return nil, nil
	}
	if err != nil {
		return nil, err
	}
	var out []savedSession
	return out, json.Unmarshal(b, &out)
}

// persistLocked writes every saved session atomically. d.mu must be held.
func (d *Daemon) persistLocked() {
	list := make([]savedSession, 0, len(d.saved))
	for _, r := range d.saved {
		list = append(list, *r)
	}
	sort.Slice(list, func(i, j int) bool { return list[i].Started.Before(list[j].Started) })
	b, _ := json.MarshalIndent(list, "", "  ")
	path := sessionsPath()
	tmp := path + ".tmp"
	if err := os.WriteFile(tmp, b, 0o600); err != nil {
		d.log.Warn("sessions.json", "err", err)
		return
	}
	if err := os.Rename(tmp, path); err != nil {
		d.log.Warn("sessions.json", "err", err)
	}
}

// updateSaved changes a saved session and persists it; no-op if id is not saved.
func (d *Daemon) updateSaved(id string, f func(r *savedSession) bool) {
	d.mu.Lock()
	defer d.mu.Unlock()
	if r, ok := d.saved[id]; ok && f(r) {
		d.persistLocked()
	}
}

// forgetSaved drops a session that ended on its own, unless the daemon is
// shutting down (then it must come back on the next start).
func (d *Daemon) forgetSaved(id string) {
	d.mu.Lock()
	defer d.mu.Unlock()
	if _, ok := d.saved[id]; !ok || d.closing {
		return
	}
	delete(d.saved, id)
	d.persistLocked()
}

// Shutdown marks the daemon as stopping: sessions that end from now on stay
// in sessions.json and are resumed by the next daemon.
func (d *Daemon) Shutdown() {
	d.mu.Lock()
	d.closing = true
	d.persistLocked() // in case the file was changed or lost meanwhile
	d.mu.Unlock()
	// No new memory extractions; running ones are cancelled with the daemon's context.
	d.Memory.Close(0)
}

// Restore resumes the interactive sessions that were running when the
// previous daemon stopped, keeping their bc ids.
func (d *Daemon) Restore() {
	list, err := loadSaved()
	if err != nil {
		d.log.Warn("sessions.json", "err", err)
		return
	}
	for _, r := range list {
		if r.ID == "" || r.ClaudeID == "" {
			continue
		}
		if _, err := d.get(r.ID); err == nil {
			continue
		}
		cmd := d.claudeCommand(plan.SessionOpts{ClaudeID: r.ClaudeID, Resume: true, Name: r.Name})
		s, err := d.startSession(r.Dir, cmd, startOpts{id: r.ID, name: r.Name, rows: r.Rows, cols: r.Cols, save: &r, resumed: true})
		if err != nil {
			d.log.Warn("session not resumed", "id", r.ID, "dir", r.Dir, "err", err)
			continue
		}
		d.log.Info("session resumed", "id", s.ID, "claude", r.ClaudeID)
	}
	// Persist only what came back (drops sessions that could not resume).
	d.mu.Lock()
	d.persistLocked()
	d.mu.Unlock()
}

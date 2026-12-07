package dashboard

import (
	"testing"

	"github.com/tomasweigenast/better-code/internal/live"
	"github.com/tomasweigenast/better-code/internal/session"
)

func (f *fake) LiveStates() map[string]live.Session { return nil }

func TestSnapshotLive(t *testing.T) {
	sessions := []session.Info{{ID: "s1", Dir: "/r", Running: true}}
	lives := map[string]live.Session{"s1": {State: live.Permission, Cost: 2,
		Permission: &live.PendingPermission{Tool: "Bash", Summary: "ls"}}}
	snap := build(sessions, nil, nil, func(d string) string { return d }, func(string, string) uint64 { return 0 }, nil, nil, lives)
	a := snap.Projects[0].Agents[0]
	if a.Live == nil || a.Live.Permission == nil || a.Live.Permission.Tool != "Bash" {
		t.Fatalf("%+v", a.Live)
	}
}

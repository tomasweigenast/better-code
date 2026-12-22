package daemon

import (
	"context"
	"encoding/json"

	"github.com/tomasweigenast/better-code/internal/memory"
)

// MemoryCall serves the dashboard's /api/memory: one memory action for the
// project whose root is root (status, enable and disable ignore root). The
// dashboard is the person, so the provenance is empty (author "dashboard").
func (d *Daemon) MemoryCall(root, action string, payload json.RawMessage) (any, error) {
	switch action {
	case "status":
		return d.MemoryStatus(), nil
	case "enable":
		return d.MemoryEnable(d.memoryContext())
	case "disable":
		return nil, d.MemoryDisable()
	case "config":
		return d.MemoryConfig(payload)
	}
	var a memoryDraftArgs
	if len(payload) > 0 {
		if err := json.Unmarshal(payload, &a); err != nil {
			return nil, err
		}
	}
	proj, err := memoryProject(root)
	if err != nil {
		return nil, err
	}
	return d.memoryAction(context.Background(), proj, action, a, memoryBy0(), memoryBy0())
}

// memoryBy0 is the provenance of a request with no agent behind it.
func memoryBy0() memory.Provenance {
	return memory.Provenance{Author: "dashboard", Source: "dashboard"}
}

// MemoryPending counts the pending proposals of each project root.
func (d *Daemon) MemoryPending(roots []string) map[string]int {
	out := map[string]int{}
	counts := d.Memory.PendingCounts()
	if len(counts) == 0 {
		return out
	}
	for _, root := range roots {
		proj, err := memoryProject(root)
		if err != nil {
			continue
		}
		if n := counts[proj.Key]; n > 0 {
			out[root] = n
		}
	}
	return out
}

// MemoryProjects is the pending proposals per project root, for every project
// with memory (not only those with a running session).
func (d *Daemon) MemoryProjects() map[string]int { return d.Memory.PendingByRoot() }

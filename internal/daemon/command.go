package daemon

import (
	"fmt"
	"time"

	"github.com/tomasweigenast/better-code/internal/proctree"
)

// KillCommand kills the command a headless agent (pid, from the tool call's
// transcript entry) has been running since since, leaving the agent alive: it
// sees the command fail and goes on. label is the command, for the log.
func (d *Daemon) KillCommand(pid int, since time.Time, label string) (string, error) {
	n, err := proctree.KillCommand(pid, since, 2*time.Second)
	if err != nil {
		return "", err
	}
	d.log.Info("killed agent command", "agent_pid", pid, "processes", n, "command", label)
	if n == 1 {
		return "command killed", nil
	}
	return fmt.Sprintf("command killed (%d processes)", n), nil
}

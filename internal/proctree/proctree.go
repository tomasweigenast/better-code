// Package proctree finds and kills one running command of a headless agent:
// the processes the agent started for it, without the agent itself. It reads
// the process table with ps (macOS and Linux).
package proctree

import (
	"errors"
	"fmt"
	"os"
	"os/exec"
	"path/filepath"
	"strconv"
	"strings"
	"syscall"
	"time"
)

// Proc is one process of a snapshot.
type Proc struct {
	PID     int
	PPID    int
	Started time.Time // second resolution
	Comm    string
}

// Snapshot returns the process table by PID.
func Snapshot() (map[int]Proc, error) {
	out, err := exec.Command("ps", "-A", "-o", "pid=,ppid=,etime=,comm=").Output()
	if err != nil {
		return nil, fmt.Errorf("ps: %w", err)
	}
	return parse(string(out), time.Now()), nil
}

func parse(out string, now time.Time) map[int]Proc {
	procs := map[int]Proc{}
	for _, line := range strings.Split(out, "\n") {
		f := strings.Fields(line)
		if len(f) < 4 {
			continue
		}
		pid, err1 := strconv.Atoi(f[0])
		ppid, err2 := strconv.Atoi(f[1])
		age, err3 := parseEtime(f[2])
		if err1 != nil || err2 != nil || err3 != nil {
			continue
		}
		procs[pid] = Proc{PID: pid, PPID: ppid, Started: now.Add(-age), Comm: strings.Join(f[3:], " ")}
	}
	return procs
}

// parseEtime reads ps's elapsed time, [[dd-]hh:]mm:ss.
func parseEtime(s string) (time.Duration, error) {
	var days int
	if d, rest, ok := strings.Cut(s, "-"); ok {
		n, err := strconv.Atoi(d)
		if err != nil {
			return 0, err
		}
		days, s = n, rest
	}
	parts := strings.Split(s, ":")
	if len(parts) < 2 || len(parts) > 3 {
		return 0, fmt.Errorf("bad etime %q", s)
	}
	secs := 0
	for _, p := range parts {
		n, err := strconv.Atoi(p)
		if err != nil {
			return 0, err
		}
		secs = secs*60 + n
	}
	return time.Duration(days)*24*time.Hour + time.Duration(secs)*time.Second, nil
}

// ErrFinished is returned when the agent has no command left to kill.
var ErrFinished = errors.New("the command already finished")

// Slack absorbs ps's second resolution and the delay between a command
// starting and its tool call being logged.
const Slack = 2 * time.Second

// Targets returns the topmost descendants of agent that started at or after
// since-Slack: the command the agent is running, not the servers or
// background shells it started before.
func Targets(procs map[int]Proc, agent int, since time.Time) []int {
	children := map[int][]int{}
	for _, p := range procs {
		children[p.PPID] = append(children[p.PPID], p.PID)
	}
	cut := since.Add(-Slack).Truncate(time.Second)
	var out []int
	var walk func(int)
	walk = func(pid int) {
		for _, c := range children[pid] {
			if !procs[c].Started.Before(cut) {
				out = append(out, c)
				continue
			}
			walk(c)
		}
	}
	walk(agent)
	return out
}

// subtree returns pid and all its descendants.
func subtree(procs map[int]Proc, pid int) []int {
	out := []int{pid}
	for i := 0; i < len(out); i++ {
		for _, p := range procs {
			if p.PPID == out[i] && p.PID != out[i] {
				out = append(out, p.PID)
			}
		}
	}
	return out
}

// ownedByBC reports whether pid descends from this process or from a bc
// process (a `bc delegate` run): only agents of bc can be targeted.
func ownedByBC(procs map[int]Proc, pid int) bool {
	self := os.Getpid()
	for seen := 0; pid > 1 && seen < 64; seen++ {
		p, ok := procs[pid]
		if !ok {
			return false
		}
		if p.PPID == self || filepath.Base(procs[p.PPID].Comm) == "bc" {
			return true
		}
		pid = p.PPID
	}
	return false
}

// KillCommand kills the command agent has been running since since (the
// time of its tool call): SIGTERM to the command and its children, SIGKILL
// after grace to whatever is left. It returns how many processes it signalled.
func KillCommand(agent int, since time.Time, grace time.Duration) (int, error) {
	if agent <= 1 {
		return 0, fmt.Errorf("invalid agent pid %d", agent)
	}
	procs, err := Snapshot()
	if err != nil {
		return 0, err
	}
	if _, ok := procs[agent]; !ok {
		return 0, ErrFinished
	}
	if !ownedByBC(procs, agent) {
		return 0, fmt.Errorf("process %d is not an agent of bc", agent)
	}
	var pids []int
	for _, t := range Targets(procs, agent, since) {
		pids = append(pids, subtree(procs, t)...)
	}
	if len(pids) == 0 {
		return 0, ErrFinished
	}
	for _, pid := range pids {
		_ = syscall.Kill(pid, syscall.SIGTERM)
	}
	deadline := time.Now().Add(grace)
	for time.Now().Before(deadline) {
		if !anyAlive(pids) {
			return len(pids), nil
		}
		time.Sleep(100 * time.Millisecond)
	}
	// Only processes still the same ones: a PID may have been reused.
	now, err := Snapshot()
	if err != nil {
		return len(pids), nil
	}
	for _, pid := range pids {
		if p, ok := now[pid]; ok && p.PPID == procs[pid].PPID && !p.Started.After(procs[pid].Started.Add(time.Second)) {
			_ = syscall.Kill(pid, syscall.SIGKILL)
		}
	}
	return len(pids), nil
}

func anyAlive(pids []int) bool {
	for _, pid := range pids {
		if syscall.Kill(pid, 0) == nil {
			return true
		}
	}
	return false
}

package proctree

import (
	"os/exec"
	"strconv"
	"strings"
	"syscall"
	"testing"
	"time"
)

func TestParseEtime(t *testing.T) {
	for in, want := range map[string]time.Duration{
		"00:05":      5 * time.Second,
		"01:02:03":   time.Hour + 2*time.Minute + 3*time.Second,
		"2-00:00:01": 48*time.Hour + time.Second,
		"10:00":      10 * time.Minute,
	} {
		got, err := parseEtime(in)
		if err != nil || got != want {
			t.Errorf("parseEtime(%q) = %v, %v; want %v", in, got, err, want)
		}
	}
	if _, err := parseEtime("x"); err == nil {
		t.Error("parseEtime(x) should fail")
	}
}

func TestTargets(t *testing.T) {
	now := time.Now().Truncate(time.Second)
	procs := parse(strings.Join([]string{
		"100 1 10:00 agent",
		"101 100 09:00 mcp-server", // started before the call
		"102 101 00:03 mcp-child",  // child of an old process: not the command
		"103 100 00:03 bash",       // the command
		"104 103 00:02 sleep",      // its child
	}, "\n"), now)
	got := Targets(procs, 100, now.Add(-3*time.Second))
	if len(got) != 2 || !(contains(got, 103) && contains(got, 102)) {
		t.Fatalf("Targets = %v, want [102 103]", got)
	}
	if sub := subtree(procs, 103); len(sub) != 2 || !contains(sub, 104) {
		t.Fatalf("subtree = %v", sub)
	}
}

func contains(s []int, v int) bool {
	for _, x := range s {
		if x == v {
			return true
		}
	}
	return false
}

// A fake agent with an old child (a server) runs a new command; killing the
// command leaves the agent and its server running.
func TestKillCommand(t *testing.T) {
	agent := exec.Command("sh", "-c", `sleep 60 & echo $!; read x; sleep 60 & echo $!; wait`)
	stdin, _ := agent.StdinPipe()
	stdout, _ := agent.StdoutPipe()
	if err := agent.Start(); err != nil {
		t.Fatal(err)
	}
	defer func() { _ = agent.Process.Kill(); _ = agent.Wait() }()
	buf := make([]byte, 64)
	readPID := func() int {
		n, err := stdout.Read(buf)
		if err != nil {
			t.Fatal(err)
		}
		pid, err := strconv.Atoi(strings.TrimSpace(string(buf[:n])))
		if err != nil {
			t.Fatal(err)
		}
		return pid
	}
	server := readPID()
	defer syscall.Kill(server, syscall.SIGKILL)
	time.Sleep(3500 * time.Millisecond) // the server is older than the slack
	since := time.Now()
	_, _ = stdin.Write([]byte("go\n"))
	command := readPID()
	defer syscall.Kill(command, syscall.SIGKILL)

	n, err := KillCommand(agent.Process.Pid, since, 2*time.Second)
	if err != nil || n != 1 {
		t.Fatalf("KillCommand = %d, %v; want 1 process", n, err)
	}
	time.Sleep(100 * time.Millisecond)
	// A zombie until sh reaps it is fine.
	if syscall.Kill(command, 0) == nil && !zombie(command) {
		t.Errorf("command %d still running", command)
	}
	if syscall.Kill(server, 0) != nil {
		t.Error("the server was killed")
	}
	if syscall.Kill(agent.Process.Pid, 0) != nil {
		t.Error("the agent was killed")
	}
	if _, err := KillCommand(agent.Process.Pid, time.Now().Add(time.Hour), time.Second); err != ErrFinished {
		t.Errorf("no command: err = %v, want ErrFinished", err)
	}
}

func zombie(pid int) bool {
	out, _ := exec.Command("ps", "-o", "stat=", "-p", strconv.Itoa(pid)).Output()
	return strings.HasPrefix(strings.TrimSpace(string(out)), "Z")
}

func TestKillCommandRejectsForeign(t *testing.T) {
	if _, err := KillCommand(1, time.Now(), time.Second); err == nil {
		t.Error("pid 1 should be rejected")
	}
}

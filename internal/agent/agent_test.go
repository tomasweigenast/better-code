package agent

import (
	"bytes"
	"context"
	"encoding/json"
	"fmt"
	"os"
	"path/filepath"
	"strings"
	"testing"

	"github.com/tomasweigenast/better-code/internal/tlog"
)

func TestArgs(t *testing.T) {
	a := Claude{}.Args(Request{Role: Roles["tests"], Effort: "high"})
	j := strings.Join(a, " ")
	for _, want := range []string{"-p", "--disallowedTools Agent", "--model sonnet", "--effort high", "--permission-mode acceptEdits"} {
		if !strings.Contains(j, want) {
			t.Errorf("missing %q in %s", want, j)
		}
	}
	if strings.Contains(strings.Join(Claude{}.Args(Request{Role: Roles["review"]}), " "), "acceptEdits") {
		t.Error("review must be read-only")
	}
}

func TestRunWithFakeClaude(t *testing.T) {
	dir := t.TempDir()
	bin := filepath.Join(dir, "fake")
	os.WriteFile(bin, []byte("#!/bin/sh\necho \"session=[$BC_SESSION_ID] delegated=$BC_DELEGATED\"\ncat\n"), 0o755)
	t.Setenv("BC_SESSION_ID", "parent")
	out, err := Claude{Bin: bin}.Run(context.Background(), Request{Role: Roles["review"], Brief: "mirá esto", Dir: dir})
	if err != nil {
		t.Fatal(err)
	}
	if !strings.Contains(out, "session=[] delegated=1") || !strings.HasSuffix(out, "mirá esto") {
		t.Fatalf("out = %q", out)
	}
	if _, err := (Claude{Bin: "/nonexistent"}).Run(context.Background(), Request{Role: Roles["review"]}); err == nil {
		t.Fatal("expected error")
	}
}

func TestRenderStream(t *testing.T) {
	in := strings.Join([]string{
		`{"type":"system","subtype":"init"}`,
		`{"type":"assistant","message":{"content":[{"type":"text","text":"Reviso calc.py."},{"type":"tool_use","name":"Read","input":{"file_path":"/r/calc.py"}}]}}`,
		`{"type":"user","message":{"content":[{"type":"tool_result"}]}}`,
		`{"type":"assistant","message":{"content":[{"type":"tool_use","name":"Bash","input":{"command":"python3 -m   unittest -v"}}]}}`,
		`{"type":"result","subtype":"success","result":"RISK calc.py:5 sin tope","is_error":false}`,
	}, "\n")
	var live strings.Builder
	ans, failed, err := renderStream(strings.NewReader(in), &live)
	if err != nil || failed || ans != "RISK calc.py:5 sin tope" {
		t.Fatal(ans, failed, err)
	}
	for _, want := range []string{"Reviso calc.py.", "→ Read: /r/calc.py", "→ Bash: python3 -m unittest -v"} {
		if !strings.Contains(live.String(), want) {
			t.Errorf("live log misses %q:\n%s", want, live.String())
		}
	}
	if ans, _, _ := renderStream(strings.NewReader("plain\ntext\n"), nil); ans != "plain\ntext" {
		t.Fatal("plain output must pass through:", ans)
	}
}

func TestToolCallsCarryAgentPID(t *testing.T) {
	dir := t.TempDir()
	bin := filepath.Join(dir, "fake")
	script := "#!/bin/sh\ncat >/dev/null\n" +
		`echo '{"type":"assistant","message":{"content":[{"type":"tool_use","id":"t1","name":"Bash","input":{"command":"sleep 1"}}]}}'` + "\n" +
		`echo '{"type":"result","subtype":"success","result":"done","is_error":false}'` + "\necho \"pid=$$\" >&2\n"
	os.WriteFile(bin, []byte(script), 0o755)
	var b bytes.Buffer
	if _, err := (Claude{Bin: bin}).Run(context.Background(), Request{Role: Roles["review"], Dir: dir, Out: &tlog.Encoder{W: &b}}); err != nil {
		t.Fatal(err)
	}
	var pid int
	for _, line := range strings.Split(strings.TrimSpace(b.String()), "\n") {
		var e tlog.Entry
		if json.Unmarshal([]byte(line), &e) == nil && e.Kind == tlog.KindTool {
			pid = e.PID
		}
	}
	if pid == 0 || !strings.Contains(b.String(), fmt.Sprintf("pid=%d", pid)) {
		t.Fatalf("tool entry pid %d, log:\n%s", pid, b.String())
	}
}

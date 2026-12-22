package agent

import (
	"bytes"
	"context"
	"os"
	"os/exec"
	"path/filepath"
	"reflect"
	"slices"
	"strings"
	"testing"

	"github.com/tomasweigenast/better-code/internal/tlog"
	"gopkg.in/yaml.v3"
)

func TestExecArgs(t *testing.T) {
	e := Exec{ID: "oc", Spec: ExecSpec{
		Command: "x", Args: []string{"run", "--model", "{model}", "--variant", "{effort}", "{prompt}"},
		EditArgs: []string{"--auto"}, Models: map[string]string{"opus": "anthropic/opus"},
	}}
	got := strings.Join(e.Args(Request{Role: Role{System: "S"}, Brief: "B"}), "|")
	if got != "run|S\n\n---\n\nB" {
		t.Fatalf("empty model/effort must drop their flags: %q", got)
	}
	got = strings.Join(e.Args(Request{Role: Roles["implement"], Brief: "B", Model: "opus", Effort: "high"}), "|")
	if !strings.HasPrefix(got, "run|--model|anthropic/opus|--variant|high|") || !strings.HasSuffix(got, "|--auto") {
		t.Fatalf("got %q", got)
	}
	// role default models are claude aliases and must not leak to other backends
	if strings.Contains(strings.Join(e.Args(Request{Role: Roles["review"]}), " "), "sonnet") {
		t.Fatal("role default model leaked")
	}
}

func TestParseResponse(t *testing.T) {
	jsonl := []byte(`{"type":"start"}
{"type":"msg","item":{"type":"agent_message","text":"uno "}}
garbage
{"type":"msg","item":{"type":"tool","text":"no"}}
{"type":"msg","item":{"type":"agent_message","text":"dos"}}
`)
	spec := ResponseSpec{Format: "jsonl", Pointer: "/item/text", Match: map[string]string{"/item/type": "agent_message"}}
	if got, err := ParseResponse(spec, jsonl); err != nil || got != "dos" {
		t.Fatal(got, err)
	}
	spec.Take = "concat"
	if got, _ := ParseResponse(spec, jsonl); got != "uno dos" {
		t.Fatal(got)
	}
	if got, err := ParseResponse(ResponseSpec{Format: "json", Pointer: "/r/0"}, []byte(`{"r":["a"]}`)); err != nil || got != "a" {
		t.Fatal(got, err)
	}
	if _, err := ParseResponse(ResponseSpec{Format: "json", Pointer: "/x"}, []byte(`{}`)); err == nil {
		t.Fatal("missing pointer must fail")
	}
}

func TestExecRunStreamsAndFallsBack(t *testing.T) {
	sh, _ := exec.LookPath("sh")
	t.Setenv("BC_SESSION_ID", "parent")
	ok := Exec{ID: "ok", Spec: ExecSpec{Command: sh, Args: []string{"-c", `echo "s=[$BC_SESSION_ID] d=$BC_DELEGATED"; cat`}}}
	var live bytes.Buffer
	out, err := ok.Run(context.Background(), Request{Role: Role{}, Brief: "hola", Dir: t.TempDir(), Out: &live})
	if err != nil || out != "s=[] d=1\nhola" || !strings.Contains(live.String(), "hola") {
		t.Fatalf("%q %v live=%q", out, err, live.String())
	}
	bad := Exec{ID: "bad", Spec: ExecSpec{Command: sh, Args: []string{"-c", "exit 3"}}}
	out, err = Chain{bad, ok}.Run(context.Background(), Request{Brief: "x", Dir: t.TempDir()})
	if err != nil || !strings.HasSuffix(out, "x") {
		t.Fatal("fallback", out, err)
	}
	if _, err := (Chain{bad, bad}).Run(context.Background(), Request{Dir: t.TempDir()}); err == nil {
		t.Fatal("all failing must error")
	}
}

func TestRegistry(t *testing.T) {
	dir := t.TempDir()
	g, p := filepath.Join(dir, "g.yml"), filepath.Join(dir, "p.yml")
	os.WriteFile(g, []byte("backends:\n  oc:\n    command: a\n    fallback: [claude]\n"), 0o600)
	os.WriteFile(p, []byte("backends:\n  oc:\n    command: b\n"), 0o600)
	reg, err := LoadRegistry(g, p, filepath.Join(dir, "missing.yml"))
	if err != nil {
		t.Fatal(err)
	}
	if reg.Specs["oc"].Command != "b" || strings.Join(reg.Names(), ",") != "claude,oc" {
		t.Fatal(reg.Specs, reg.Names())
	}
	if b, _ := reg.Get(""); b.Name() != "claude" {
		t.Fatal("default must be claude")
	}
	if _, err := reg.Get("nope"); err == nil {
		t.Fatal("unknown backend")
	}
	os.WriteFile(p, []byte("backends:\n  oc:\n    command: b\n    input: argument\n"), 0o600)
	if _, err := LoadRegistry(p); err == nil {
		t.Fatal("argument input without {prompt} must fail")
	}
	os.WriteFile(p, []byte("backends:\n  oc:\n    command: b\n    fallback: [zz]\n"), 0o600)
	if _, err := LoadRegistry(p); err == nil {
		t.Fatal("unknown fallback must fail")
	}
	os.WriteFile(p, []byte(Example), 0o600)
	if _, err := LoadRegistry(p); err != nil {
		t.Fatal("example must parse:", err)
	}
}

func TestWithFilesAndSnapshot(t *testing.T) {
	dir := t.TempDir()
	os.WriteFile(filepath.Join(dir, "a.go"), []byte("package a"), 0o644)
	got, err := WithFiles("¿qué?", dir, []string{"a.go"})
	if err != nil || !strings.Contains(got, `"path":"a.go","content":"package a"`) {
		t.Fatal(got, err)
	}
	if _, err := WithFiles("q", dir, []string{"../x"}); err == nil {
		t.Fatal("outside dir must fail")
	}
	if _, err := exec.LookPath("git"); err != nil {
		t.Skip("no git")
	}
	run := func(args ...string) {
		c := exec.Command("git", args...)
		c.Dir = dir
		if out, err := c.CombinedOutput(); err != nil {
			t.Fatal(string(out))
		}
	}
	run("init", "-q")
	os.WriteFile(filepath.Join(dir, ".gitignore"), []byte("secret\n"), 0o644)
	os.WriteFile(filepath.Join(dir, "secret"), []byte("x"), 0o644)
	os.MkdirAll(filepath.Join(dir, "sub"), 0o755)
	os.WriteFile(filepath.Join(dir, "sub", "b.txt"), []byte("b"), 0o644)
	snap, cleanup, err := Snapshot(dir)
	if err != nil {
		t.Fatal(err)
	}
	defer cleanup()
	if _, err := os.Stat(filepath.Join(snap, "sub", "b.txt")); err != nil {
		t.Fatal("untracked file must be copied")
	}
	if _, err := os.Stat(filepath.Join(snap, "secret")); err == nil {
		t.Fatal("ignored file must not be copied")
	}
}

func TestRegistryInfos(t *testing.T) {
	reg := &Registry{Specs: map[string]ExecSpec{
		"oc": {Command: "oc", Args: []string{"--model", "{model}", "--effort", "{effort}"}, Model: "x/def",
			Models: map[string]string{"opus": "x/o", "sonnet": "x/def", "fast": "x/f"}},
		"plain": {Command: "p", Args: []string{"{model}"}},
	}}
	got := reg.Infos()
	if len(got) != 3 || got[0].Name != "claude" || got[1].Name != "oc" || got[2].Name != "plain" {
		t.Fatalf("infos: %+v", got)
	}
	if strings.Join(got[0].Models, ",") != "opus,sonnet,haiku" || len(got[0].Efforts) != 5 || got[0].DefaultModel != "" {
		t.Fatalf("claude: %+v", got[0])
	}
	if strings.Join(got[1].Models, ",") != "x/def,fast,opus,sonnet" || got[1].DefaultModel != "x/def" || len(got[1].Efforts) != 5 {
		t.Fatalf("oc: %+v", got[1])
	}
	if got[2].Models == nil || got[2].Efforts == nil || len(got[2].Models) != 0 || len(got[2].Efforts) != 0 {
		t.Fatalf("plain: %+v", got[2])
	}
}

func TestPresetsMatchExample(t *testing.T) {
	var f backendsFile
	if err := yaml.Unmarshal([]byte(Example), &f); err != nil {
		t.Fatal(err)
	}
	for name, s := range f.Backends {
		if !reflect.DeepEqual(Presets[name], s) {
			t.Errorf("preset %s = %+v, Example has %+v", name, Presets[name], s)
		}
	}
	for name, s := range Presets {
		if err := s.Validate(name); err != nil {
			t.Error(err)
		}
	}
	if err := ValidName("claude"); err == nil {
		t.Error("claude accepted")
	}
	if err := ValidName("Bad Name"); err == nil {
		t.Error("bad name accepted")
	}
	if err := ValidName("my-cli_2"); err != nil {
		t.Error(err)
	}
}

func TestBackendEffortConfiguration(t *testing.T) {
	spec := ExecSpec{
		Command:       "sh",
		Args:          []string{"-c", `printf '%s' "$1"`, "check", "--effort={effort}"},
		Efforts:       []string{"fast", "deep"},
		DefaultEffort: "fast",
	}
	if err := spec.Validate("custom"); err != nil {
		t.Fatal(err)
	}
	info := spec.Info("custom")
	if info.DefaultEffort != "fast" || !reflect.DeepEqual(info.Efforts, []string{"fast", "deep"}) {
		t.Fatal(info)
	}
	backend := Exec{ID: "custom", Spec: spec}
	req := Request{Role: Roles["review"], Dir: t.TempDir()}
	for _, tc := range []struct{ effort, want string }{{"", "--effort=fast"}, {"deep", "--effort=deep"}} {
		req.Effort = tc.effort
		got, err := backend.Run(context.Background(), req)
		if err != nil || got != tc.want {
			t.Fatalf("effort %q: got %q, %v", tc.effort, got, err)
		}
	}
	req.Effort = "high"
	if _, err := backend.Run(context.Background(), req); err == nil {
		t.Fatal("explicit unsupported effort should fail")
	}
	first := backend
	first.Spec.Args = []string{"-c", "exit 1", "check", "{effort}"}
	fallback := backend
	fallback.Spec.Efforts = []string{"normal"}
	fallback.Spec.DefaultEffort = "normal"
	req.Effort = "deep"
	if got, err := (Chain{first, fallback}).Run(context.Background(), req); err != nil || got != "--effort=normal" {
		t.Fatalf("fallback effort: %q, %v", got, err)
	}
	spec.DefaultEffort = ""
	spec.Args = []string{"--effort", "{effort}"}
	if got := (Exec{Spec: spec}).Args(Request{Role: Roles["review"]}); len(got) != 0 {
		t.Fatal("unsupported role effort should drop the flag:", got)
	}
	spec.DefaultEffort = "unknown"
	if err := spec.Validate("custom"); err == nil {
		t.Fatal("default must be in the list")
	}
	spec.DefaultEffort, spec.Args = "", []string{"run"}
	if err := spec.Validate("custom"); err == nil {
		t.Fatal("efforts require a placeholder")
	}
}

func TestCommandCodeTranscript(t *testing.T) {
	bin := filepath.Join(t.TempDir(), "cmd")
	err := os.WriteFile(bin, []byte(`#!/bin/sh
printf '%s\n' '{"type":"event","event":{"type":"model_request_start","model":"deepseek/test"}}'
printf '%s\n' '{"type":"event","event":{"type":"tool_queued","toolCallId":"a","toolName":"read_file","input":{"path":"test.go"}}}'
printf '%s\n' '{"type":"event","event":{"type":"tool_queued","toolCallId":"b","toolName":"grep","input":{"pattern":"test"}}}'
printf '%s\n' '{"type":"event","event":{"type":"tool_running","toolCallId":"b","toolName":"grep","description":"grep"}}'
printf '%s\n' '{"type":"event","event":{"type":"tool_running","toolCallId":"a","toolName":"read_file","description":"read_file"}}'
printf '%s\n' '{"type":"event","event":{"type":"tool_errored","toolCallId":"b","error":"Invalid search"}}'
printf '%s\n' '{"type":"event","event":{"type":"tool_completed","toolCallId":"a","result":[{"type":"text","text":"package test"}]}}'
printf '%s\n' '{"type":"event","event":{"type":"model_request_start","model":"deepseek/test"}}'
printf '%s\n' '{"type":"event","event":{"type":"model_request_start","model":"fallback/test"}}'
printf '%s\n' '{"type":"event","event":{"type":"tool_running","toolName":"read_file","description":"Reading other.go"}}'
printf '%s\n' '{"type":"event","event":{"type":"tool_queued","toolCallId":"c","toolName":"shell_command","input":{"command":"go test ./..."}}}'
printf '%s\n' '{"type":"event","event":{"type":"tool_hook_blocked","toolCallId":"c","toolName":"shell_command","hookOutput":"needs --yolo"}}'
printf '%s\n' '{"type":"event","event":{"type":"message_end","content":[{"type":"text","text":"Final answer"}]}}'
printf '%s\n' '{"type":"result","subtype":"success","finalText":"Final answer"}'
`), 0o700)
	if err != nil {
		t.Fatal(err)
	}
	spec := Presets["cmd"]
	spec.Command = bin
	var out sink
	answer, err := (Exec{ID: "cmd", Spec: spec}).Run(context.Background(), Request{Out: &out})
	if err != nil || answer != "Final answer" {
		t.Fatalf("answer %q: %v", answer, err)
	}
	want := []tlog.Entry{
		{Kind: tlog.KindPhase, Text: "Model: deepseek/test"},
		{Kind: tlog.KindTool, ID: "b", Tool: "Grep", Text: "Grep: test", Input: "test"},
		{Kind: tlog.KindTool, ID: "a", Tool: "Read", Text: "Read: test.go", Input: "test.go"},
		{Kind: tlog.KindResult, ID: "b", Error: true, Output: "Invalid search"},
		{Kind: tlog.KindResult, ID: "a", Output: "package test"},
		{Kind: tlog.KindPhase, Text: "Model: fallback/test"},
		{Kind: tlog.KindTool, Tool: "Read", Text: "Reading other.go"},
		{Kind: tlog.KindTool, ID: "c", Tool: "Bash", Text: "Bash: go test ./...", Input: "go test ./..."},
		{Kind: tlog.KindResult, ID: "c", Error: true, Output: "needs --yolo"},
		{Kind: tlog.KindAgent, Text: "Final answer"},
	}
	for i, e := range out.got {
		if (e.Kind == tlog.KindTool) != (e.PID != 0) {
			t.Fatalf("entry %d: pid %d on a %s entry", i, e.PID, e.Kind)
		}
		out.got[i].PID = 0
	}
	if !reflect.DeepEqual(out.got, want) {
		t.Fatalf("unexpected transcript: %+v", out.got)
	}
}

func TestCodexTranscriptKeepsDiagnosticsSeparate(t *testing.T) {
	bin := filepath.Join(t.TempDir(), "codex")
	err := os.WriteFile(bin, []byte(`#!/bin/sh
echo 'MCP server unavailable' >&2
printf '%s\n' '{"type":"thread.started"}' '{"type":"turn.started"}'
printf '%s\n' '{"type":"item.started","item":{"id":"1","type":"command_execution","command":"git status"}}'
printf '%s\n' '{"type":"item.completed","item":{"id":"1","type":"command_execution","exit_code":0,"aggregated_output":"clean"}}'
printf '%s\n' '{"type":"item.completed","item":{"id":"2","type":"agent_message","text":"Finished"}}'
if [ "$1" = fail ]; then
	printf '%s\n' '{"type":"turn.failed","error":{"message":"Model request failed"}}'
	exit 1
fi
printf '%s\n' '{"type":"turn.completed"}'
`), 0o700)
	if err != nil {
		t.Fatal(err)
	}
	spec := Presets["codex"]
	spec.Command = bin
	var out bytes.Buffer
	answer, err := (Exec{ID: "codex", Spec: spec}).Run(context.Background(), Request{Out: &out})
	if err != nil || answer != "Finished" {
		t.Fatalf("answer %q: %v", answer, err)
	}
	log := out.String()
	if !strings.Contains(log, "Waiting for Codex") || !strings.Contains(log, "git status") ||
		strings.Count(log, "Finished") != 1 || strings.Contains(log, "MCP server unavailable") {
		t.Fatalf("unexpected transcript: %q", log)
	}

	spec.Args = []string{"fail"}
	out.Reset()
	answer, err = (Exec{ID: "codex", Spec: spec}).Run(context.Background(), Request{Out: &out})
	if err == nil || answer != "Finished" || !strings.Contains(err.Error(), "Model request failed") ||
		!strings.Contains(err.Error(), "MCP server unavailable") || strings.Contains(out.String(), "MCP server unavailable") {
		t.Fatalf("answer %q, error %v, transcript %q", answer, err, out.String())
	}
}

func TestRunArgsOnlyForRolesThatRunCommands(t *testing.T) {
	e := Exec{ID: "x", Spec: ExecSpec{Command: "x", Args: []string{"-p"}, RunArgs: []string{"--yolo"}}}
	if got := e.Args(Request{Role: Roles["tests"]}); !slices.Contains(got, "--yolo") {
		t.Fatalf("tests: %v", got)
	}
	if got := e.Args(Request{Role: Roles["review"]}); slices.Contains(got, "--yolo") {
		t.Fatalf("review: %v", got)
	}
}

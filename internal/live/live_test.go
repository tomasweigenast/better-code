package live

import (
	"os"
	"path/filepath"
	"testing"
	"time"
)

type clock struct{ t time.Time }

func (c *clock) now() time.Time { return c.t }

func TestPermissionSetAndCleared(t *testing.T) {
	c := &clock{time.Unix(1000, 0)}
	tr := New(c.now)
	tr.Hook("s", "PermissionRequest", []byte(`{"tool_name":"Bash","tool_input":{"command":"rm -rf build"},"permission_suggestions":[{"type":"addRules"}]}`))
	s, _ := tr.Get("s")
	if s.State != Permission || s.Permission == nil || s.Permission.Summary != "rm -rf build" || !s.Permission.Suggestions {
		t.Fatalf("%+v %+v", s, s.Permission)
	}
	r := tr.Hook("s", "Notification", []byte(`{"message":"Claude needs your permission to use Bash","notification_type":"permission_prompt"}`))
	if !r.Duplicate {
		t.Fatal("notification should be a duplicate")
	}
	tr.Hook("s", "PostToolUse", []byte(`{"tool_name":"Bash"}`))
	if s, _ := tr.Get("s"); s.Permission != nil || s.State != Working {
		t.Fatalf("not cleared: %+v", s)
	}
	for _, ev := range []string{"Stop", "UserPromptSubmit", "SessionEnd"} {
		tr.Hook("s", "PermissionRequest", []byte(`{"tool_name":"Edit","tool_input":{"file_path":"/a.go"}}`))
		tr.Hook("s", ev, nil)
		if s, _ := tr.Get("s"); s.Permission != nil {
			t.Fatalf("%s did not clear", ev)
		}
	}
	tr.Hook("s", "PermissionRequest", []byte(`{"tool_name":"WebFetch","tool_input":{"url":"https://x"}}`))
	tr.KeySent("s", []byte{0x1b})
	if s, _ := tr.Get("s"); s.Permission != nil || s.State != Idle {
		t.Fatalf("esc did not clear: %+v", s)
	}
}

func TestNotificationTypes(t *testing.T) {
	tr := New(nil)
	r := tr.Hook("s", "Notification", []byte(`{"message":"Claude is waiting for your input","notification_type":"idle_prompt"}`))
	if s, _ := tr.Get("s"); s.State != WaitingInput || !r.WaitingInput {
		t.Fatalf("%+v %+v", s, r)
	}
	r = tr.Hook("s", "Notification", []byte(`{"message":"API Error: rate limit reached, retrying in 30s"}`))
	if !r.APIError || r.Duplicate {
		t.Fatalf("%+v", r)
	}
}

func TestActivity(t *testing.T) {
	tr := New(nil)
	tr.Hook("s", "PreToolUse", []byte(`{"tool_name":"Bash","tool_input":{"command":"go test ./..."}}`))
	if s, _ := tr.Get("s"); s.Activity != "Bash: go test ./..." || s.State != Working {
		t.Fatalf("%+v", s)
	}
}

func TestStatusLineContextWarnOnce(t *testing.T) {
	tr := New(nil)
	al := tr.StatusLine("s", []byte(`{"model":{"id":"claude-x","display_name":"X"},"cost":{"total_cost_usd":0.42},"context_window":{"context_window_size":200000,"current_usage":{"input_tokens":100000,"cache_read_input_tokens":80000}}}`))
	s, _ := tr.Get("s")
	if s.Model != "X" || s.Cost != 0.42 || s.Context != 90 || len(al) != 1 || al[0].Kind != "context" {
		t.Fatalf("%+v %+v", s, al)
	}
	if al := tr.StatusLine("s", []byte(`{"context_window":{"used_percentage":91}}`)); len(al) != 0 {
		t.Fatal("warned twice")
	}
}

func TestStuck(t *testing.T) {
	c := &clock{time.Unix(1000, 0)}
	tr := New(c.now)
	tr.Hook("s", "UserPromptSubmit", nil)
	c.t = c.t.Add(5 * time.Minute)
	if al := tr.Check(map[string]uint64{"s": 10}, 10*time.Minute); len(al) != 0 {
		t.Fatal(al)
	}
	c.t = c.t.Add(9 * time.Minute) // output at minute 5 resets the timer
	if al := tr.Check(map[string]uint64{"s": 10}, 10*time.Minute); len(al) != 0 {
		t.Fatal(al)
	}
	c.t = c.t.Add(2 * time.Minute)
	al := tr.Check(map[string]uint64{"s": 10}, 10*time.Minute)
	if len(al) != 1 || al[0].Kind != "stuck" {
		t.Fatal(al)
	}
	if s, _ := tr.Get("s"); s.State != Stuck {
		t.Fatal(s.State)
	}
	if al := tr.Check(map[string]uint64{"s": 10}, 10*time.Minute); len(al) != 0 {
		t.Fatal("alerted twice")
	}
	tr.Check(map[string]uint64{"s": 11}, 10*time.Minute)
	if s, _ := tr.Get("s"); s.State != Working {
		t.Fatal("output should un-stick", s.State)
	}
}

func TestTailTranscript(t *testing.T) {
	p := filepath.Join(t.TempDir(), "t.jsonl")
	lines := `{"type":"user","message":{"content":"hi"}}
{"type":"assistant","message":{"model":"claude-m","content":[{"type":"tool_use","name":"TodoWrite","input":{"todos":[{"content":"a","status":"completed","activeForm":"Doing a"},{"content":"b","status":"in_progress","activeForm":"Doing b"},{"content":"c","status":"pending","activeForm":"Doing c"}]}}],"usage":{"input_tokens":10,"output_tokens":5}}}
`
	os.WriteFile(p, []byte(lines), 0o600)
	tr := New(nil)
	tr.Hook("s", "UserPromptSubmit", []byte(`{"transcript_path":"`+p+`"}`))
	tr.Tail("s")
	s, _ := tr.Get("s")
	if s.Todos == nil || s.Todos.Done != 1 || s.Todos.Total != 3 || s.Todos.Current != "Doing b" || s.OutputTokens != 5 || s.Model != "claude-m" {
		t.Fatalf("%+v %+v", s, s.Todos)
	}
	// Appending a partial line, then completing it.
	f, _ := os.OpenFile(p, os.O_APPEND|os.O_WRONLY, 0)
	f.WriteString(`{"type":"assistant","message":{"content":[],"usage":{"output_tokens":7}`)
	tr.Tail("s")
	f.WriteString("}}\n")
	f.Close()
	tr.Tail("s")
	if s, _ := tr.Get("s"); s.OutputTokens != 12 {
		t.Fatal(s.OutputTokens)
	}
}

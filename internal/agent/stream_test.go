package agent

import (
	"bytes"
	"strings"
	"testing"

	"github.com/tomasweigenast/better-code/internal/tlog"
)

type sink struct{ got []tlog.Entry }

func (s *sink) Emit(e tlog.Entry) { s.got = append(s.got, e) }
func (s *sink) Write(p []byte) (int, error) {
	s.Emit(tlog.Entry{Kind: tlog.KindOutput, Text: string(p)})
	return len(p), nil
}

func TestRenderStreamEntries(t *testing.T) {
	in := strings.Join([]string{
		`{"type":"assistant","message":{"content":[{"type":"text","text":"looking"},{"type":"tool_use","id":"t1","name":"Bash","input":{"command":"ls -la"}}]}}`,
		`{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"t1","content":[{"type":"text","text":"a\nb"}],"is_error":true}]}}`,
		`{"type":"result","result":"done"}`,
	}, "\n")
	s := &sink{}
	ans, failed, err := renderStream(strings.NewReader(in), s)
	if err != nil || failed || ans != "done" {
		t.Fatalf("%q %v %v", ans, failed, err)
	}
	if len(s.got) != 3 {
		t.Fatalf("entries %+v", s.got)
	}
	if e := s.got[1]; e.Kind != tlog.KindTool || e.ID != "t1" || e.Input != "ls -la" || e.Text != "Bash: ls -la" {
		t.Fatalf("tool %+v", e)
	}
	if e := s.got[2]; e.Kind != tlog.KindResult || e.ID != "t1" || e.Output != "a\nb" || !e.Error {
		t.Fatalf("result %+v", e)
	}
}

func TestRenderStreamPlainText(t *testing.T) {
	var b bytes.Buffer
	ans, _, _ := renderStream(strings.NewReader(`{"type":"assistant","message":{"content":[{"type":"tool_use","id":"t","name":"Read","input":{"file_path":"x.go"}}]}}`+"\nplain\n"), &b)
	if b.String() != "  → Read: x.go\nplain\n" || ans != "plain" {
		t.Fatalf("%q %q", b.String(), ans)
	}
}

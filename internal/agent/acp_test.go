package agent

import (
	"bytes"
	"context"
	"encoding/json"
	"os"
	"path/filepath"
	"strings"
	"testing"
	"time"
)

func TestACPProcess(t *testing.T) {
	backend := Exec{
		ID: "cmd-acp",
		Spec: ExecSpec{
			Transport: "acp", Command: "sh", Timeout: "5s",
			Model: "example", Models: map[string]string{"example": "provider/model"},
			ACPAllowCommands: []string{"go test ./..."},
			Args: []string{"-c", `
set -eu
read -r req
case "$req" in *initialize*) ;; *) exit 7;; esac
echo '{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":1}}'
read -r req
case "$req" in *session/new*) ;; *) exit 7;; esac
echo '{"jsonrpc":"2.0","id":2,"result":{"sessionId":"fixture","configOptions":[{"id":"model"},{"id":"effort"}]}}'
read -r req
case "$req" in *session/set_mode*default*) ;; *) exit 7;; esac
echo '{"jsonrpc":"2.0","id":3,"result":{}}'
read -r req
case "$req" in *session/set_config_option*provider/model*) ;; *) exit 7;; esac
echo '{"jsonrpc":"2.0","id":4,"result":{"configOptions":[{"id":"effort"}]}}'
read -r req
case "$req" in *session/set_config_option*high*) ;; *) exit 7;; esac
echo '{"jsonrpc":"2.0","id":5,"result":{"configOptions":[]}}'
read -r req
case "$req" in *session/prompt*example-task*) ;; *) exit 7;; esac
printf '{"jsonrpc":"2.0","id":"ask-1","method":"session/request_permission","params":{"sessionId":"fixture","toolCall":{"toolCallId":"test","kind":"execute","rawInput":{"command":"go test ./...","cwd":"%s"}},"options":[{"optionId":"once","kind":"allow_once"},{"optionId":"reject","kind":"reject_once"}]}}\n' "$PWD"
read -r req
case "$req" in *ask-1*once*) ;; *) exit 7;; esac
echo '{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"fixture","update":{"sessionUpdate":"tool_call","toolCallId":"test","kind":"execute","title":"go test"}}}'
echo '{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"fixture","update":{"sessionUpdate":"tool_call_update","toolCallId":"test","status":"completed","content":[{"type":"content","content":{"type":"text","text":"PASS"}}]}}}'
echo '{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"fixture","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"RESULTADO: "}}}}'
echo '{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"fixture","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"OK"}}}}'
echo '{"jsonrpc":"2.0","id":6,"result":{"stopReason":"end_turn"}}'
`},
		},
	}
	var log bytes.Buffer
	answer, err := backend.Run(context.Background(), Request{
		Dir: t.TempDir(), Role: Roles["tests"], Brief: "example-task", Effort: "high", Out: &log,
	})
	if err != nil || answer != "RESULTADO: OK" ||
		!strings.Contains(log.String(), "Approved once") || !strings.Contains(log.String(), "go test") {
		t.Fatalf("answer %q, error %v, transcript %s", answer, err, &log)
	}
}

func TestACPPermissionPolicies(t *testing.T) {
	dir := t.TempDir()
	outside := t.TempDir()
	if err := os.Symlink(outside, filepath.Join(dir, "escape")); err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(filepath.Join(dir, "app.go"), nil, 0600); err != nil {
		t.Fatal(err)
	}
	if err := os.Symlink("app.go", filepath.Join(dir, "app_test.go")); err != nil {
		t.Fatal(err)
	}
	cases := []struct {
		name, policy, kind, input, selected string
		ask                                 bool
	}{
		{name: "automatic test edit", policy: "auto", kind: "edit", input: `{"file_path":"new_test.go"}`, selected: "yes"},
		{name: "manual test edit", policy: "manual", kind: "edit", input: `{"file_path":"new_test.go"}`, selected: "yes", ask: true},
		{name: "automatic change not preapproved", policy: "auto", kind: "edit", input: `{"file_path":"app.go"}`, selected: "yes", ask: true},
		{name: "strict production change", policy: "strict", kind: "edit", input: `{"file_path":"app.go"}`, selected: "no"},
		{name: "strict outside worktree", policy: "strict", kind: "edit", input: `{"file_path":"escape/new_test.go"}`, selected: "no"},
		{name: "strict symlink to source", policy: "strict", kind: "edit", input: `{"file_path":"app_test.go"}`, selected: "no"},
	}
	for _, tc := range cases {
		t.Run(tc.name, func(t *testing.T) {
			var reply bytes.Buffer
			ctx, cancel := context.WithTimeout(context.Background(), 2*time.Second)
			defer cancel()
			c := acpClient{
				session: "fixture", policy: tc.policy, ctx: ctx, wire: json.NewEncoder(&reply),
				decisions: make(chan acpDecision, 1),
				req: Request{Dir: dir, Role: Roles["tests"], ApproveACP: func(context.Context, string) bool {
					return true
				}},
			}
			p := `{"sessionId":"fixture","toolCall":{"kind":"` + tc.kind + `","rawInput":` + tc.input +
				`},"options":[{"optionId":"yes","kind":"allow_once"},{"optionId":"no","kind":"reject_once"}]}`
			err := c.event(acpMessage{ID: json.RawMessage("42"), Method: "session/request_permission", Params: json.RawMessage(p)})
			if err != nil {
				t.Fatal(err)
			}
			if tc.ask {
				select {
				case d := <-c.decisions:
					if err := c.replyPermission(d); err != nil {
						t.Fatal(err)
					}
				case <-ctx.Done():
					t.Fatal("expected a manual permission request")
				}
			}
			c.pending.Wait()
			if !strings.Contains(reply.String(), `"optionId":"`+tc.selected+`"`) {
				t.Fatalf("unexpected ACP response: %s", &reply)
			}
		})
	}
}

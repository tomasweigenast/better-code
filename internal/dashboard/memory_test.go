package dashboard

import (
	"encoding/json"
	"net/http"
	"net/http/httptest"
	"strings"
	"testing"
)

// memFake serves only the memory part; the embedded Backend is nil and is
// never called by the memory routes.
type memFake struct {
	Backend
	calls []string
}

func (m *memFake) MemoryCall(root, action string, payload json.RawMessage) (any, error) {
	m.calls = append(m.calls, root+"|"+action+"|"+string(payload))
	return map[string]any{"ok": action}, nil
}

func (m *memFake) MemoryPending(roots []string) map[string]int { return map[string]int{} }

func (m *memFake) MemoryProjects() map[string]int { return map[string]int{} }

func TestMemoryRoutesForwardActions(t *testing.T) {
	fake := &memFake{}
	s := &Server{b: fake}
	mux := http.NewServeMux()
	s.memRoutes(mux)
	ts := httptest.NewServer(s.guard(mux))
	defer ts.Close()

	do := func(method, path, body string, xbc bool) *http.Response {
		t.Helper()
		req, _ := http.NewRequest(method, ts.URL+path, strings.NewReader(body))
		req.Header.Set("Content-Type", "application/json")
		if xbc {
			req.Header.Set("X-BC", "1")
		}
		resp, err := http.DefaultClient.Do(req)
		if err != nil {
			t.Fatal(err)
		}
		resp.Body.Close()
		return resp
	}

	// Writes need X-BC.
	if r := do(http.MethodPost, "/api/memory", `{"project":"/p"}`, false); r.StatusCode != http.StatusForbidden {
		t.Fatalf("add without X-BC: %d", r.StatusCode)
	}
	do(http.MethodPost, "/api/memory", `{"project":"/p","type":"fact","title":"t","content":"c","topic":"x"}`, true)
	do(http.MethodPost, "/api/memory/7/update", `{"project":"/p","patch":{"title":"n"}}`, true)
	do(http.MethodPost, "/api/memory/7/pin", `{"project":"/p","pinned":true}`, true)
	do(http.MethodPost, "/api/memory/7/delete", `{"project":"/p","hard":true}`, true)
	do(http.MethodPost, "/api/memory/proposals/p1/approve", `{"project":"/p"}`, true)
	do(http.MethodPost, "/api/memory/proposals/p1/reject", `{"project":"/p","reason":"no"}`, true)
	do(http.MethodPost, "/api/memory/proposals/approve", `{"project":"/p","ids":["p1","p2"]}`, true)
	do(http.MethodPost, "/api/memory/proposals/p1/edit", `{"project":"/p","edit":{"title":"e"}}`, true)
	do(http.MethodGet, "/api/memory/list?project=/p&q=algo", "", false)
	do(http.MethodGet, "/api/memory/7?project=/p&history=1", "", false)
	do(http.MethodGet, "/api/memory/status", "", false)
	do(http.MethodPost, "/api/memory/enable", "", true)

	want := []string{
		`/p|add|{"title":"t","type":"fact","content":"c","topic":"x"}`,
		`/p|update|{"id":7,"patch":{"title":"n"}}`,
		`/p|pin|{"id":7,"pinned":true}`,
		`/p|rm|{"hard":true,"id":7}`,
		`/p|approve|{"ids":["p1"]}`,
		`/p|reject|{"ids":["p1"],"reason":"no"}`,
		`/p|approve|{"ids":["p1","p2"]}`,
		`/p|edit|{"edit":{"title":"e"},"ids":["p1"]}`,
		`/p|search|{"explicit":true,"limit":0,"query":"algo"}`,
		`/p|get|{"history":true,"id":7}`,
		`|status|`,
		`|enable|`,
	}
	if len(fake.calls) != len(want) {
		t.Fatalf("calls: %d\n%s", len(fake.calls), strings.Join(fake.calls, "\n"))
	}
	for i := range want {
		got := fake.calls[i]
		// Key order of the forwarded JSON is not part of the contract: compare as objects.
		if !sameCall(got, want[i]) {
			t.Errorf("call %d:\n got %s\nwant %s", i, got, want[i])
		}
	}
}

// sameCall compares "root|action|json" with the JSON compared as values.
func sameCall(a, b string) bool {
	pa, pb := strings.SplitN(a, "|", 3), strings.SplitN(b, "|", 3)
	if len(pa) != 3 || len(pb) != 3 || pa[0] != pb[0] || pa[1] != pb[1] {
		return false
	}
	if pa[2] == "" || pb[2] == "" {
		return pa[2] == pb[2]
	}
	var x, y any
	if json.Unmarshal([]byte(pa[2]), &x) != nil || json.Unmarshal([]byte(pb[2]), &y) != nil {
		return false
	}
	xb, _ := json.Marshal(x)
	yb, _ := json.Marshal(y)
	return string(xb) == string(yb)
}

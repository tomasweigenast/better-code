package otel

import (
	"fmt"
	"net/http"
	"net/http/httptest"
	"strings"
	"testing"
)

type rec struct{ calls []string }

func (r *rec) add(s string) { r.calls = append(r.calls, s) }
func (r *rec) Cost(id string, usd float64, cum bool) {
	r.add(fmt.Sprintf("cost %s %g", id, usd))
}
func (r *rec) Tokens(id string, in, out int64, cum bool) {
	r.add(fmt.Sprintf("tok %s %d/%d", id, in, out))
}
func (r *rec) ToolDecision(id, tool, dec, src string) {
	r.add("dec " + id + " " + tool + " " + dec + " " + src)
}
func (r *rec) APIError(id, msg string) { r.add("err " + id + " " + msg) }

func post(t *testing.T, h http.Handler, path, body string) int {
	req := httptest.NewRequest("POST", path, strings.NewReader(body))
	w := httptest.NewRecorder()
	h.ServeHTTP(w, req)
	return w.Code
}

func newH(r *rec) *Handler {
	return &Handler{Sink: r, Resolve: func(a map[string]string) string {
		if v := a[SessionAttr]; v != "" {
			return v
		}
		if a["session.id"] == "claude-1" {
			return "bc1"
		}
		return ""
	}}
}

const metricsBody = `{"resourceMetrics":[{"resource":{"attributes":[{"key":"bc.session_id","value":{"stringValue":"s1"}}]},
"scopeMetrics":[{"metrics":[
{"name":"claude_code.cost.usage","sum":{"aggregationTemporality":1,"dataPoints":[{"asDouble":0.25,"attributes":[{"key":"model","value":{"stringValue":"x"}}]}]}},
{"name":"claude_code.token.usage","sum":{"aggregationTemporality":2,"dataPoints":[
 {"asInt":"120","attributes":[{"key":"type","value":{"stringValue":"input"}}]},
 {"asInt":"30","attributes":[{"key":"type","value":{"stringValue":"output"}}]},
 {"asInt":"999","attributes":[{"key":"type","value":{"stringValue":"cacheRead"}}]}]}}]}]}]}`

func TestMetrics(t *testing.T) {
	r := &rec{}
	if c := post(t, newH(r), "/v1/metrics", metricsBody); c != 200 {
		t.Fatal(c)
	}
	want := []string{"cost s1 0.25", "tok s1 120/0", "tok s1 0/30"}
	if strings.Join(r.calls, "|") != strings.Join(want, "|") {
		t.Fatalf("%q", r.calls)
	}
}

func TestLogs(t *testing.T) {
	r := &rec{}
	body := `{"resourceLogs":[{"resource":{"attributes":[]},"scopeLogs":[{"logRecords":[
{"body":{"stringValue":"claude_code.tool_decision"},"attributes":[
 {"key":"session.id","value":{"stringValue":"claude-1"}},
 {"key":"event.name","value":{"stringValue":"tool_decision"}},
 {"key":"tool_name","value":{"stringValue":"Bash"}},
 {"key":"decision","value":{"stringValue":"accept"}},
 {"key":"source","value":{"stringValue":"config"}}]},
{"body":{"stringValue":"claude_code.api_error"},"attributes":[
 {"key":"session.id","value":{"stringValue":"claude-1"}},
 {"key":"error","value":{"stringValue":"rate limited"}},
 {"key":"status_code","value":{"stringValue":"429"}}]},
{"body":{"stringValue":"claude_code.user_prompt"},"attributes":[{"key":"session.id","value":{"stringValue":"claude-1"}}]},
{"body":{"stringValue":"claude_code.api_error"},"attributes":[{"key":"session.id","value":{"stringValue":"other"}}]}
]}]}]}`
	if c := post(t, newH(r), "/v1/logs", body); c != 200 {
		t.Fatal(c)
	}
	want := []string{"dec bc1 Bash accept config", "err bc1 rate limited (status 429)"}
	if strings.Join(r.calls, "|") != strings.Join(want, "|") {
		t.Fatalf("%q", r.calls)
	}
}

func TestBadRequests(t *testing.T) {
	h := newH(&rec{})
	if c := post(t, h, "/v1/metrics", "{nope"); c != 400 {
		t.Fatal(c)
	}
	if c := post(t, h, "/v1/other", "{}"); c != 404 {
		t.Fatal(c)
	}
	req := httptest.NewRequest("GET", "/v1/logs", nil)
	w := httptest.NewRecorder()
	h.ServeHTTP(w, req)
	if w.Code != 405 {
		t.Fatal(w.Code)
	}
}

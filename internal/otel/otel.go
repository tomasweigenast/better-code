// Package otel is a minimal OTLP/HTTP JSON receiver for Claude Code's
// OpenTelemetry export (metrics and logs). It only extracts what bc uses:
// cost and token counters, tool permission decisions and API errors.
package otel

import (
	"encoding/json"
	"io"
	"net/http"
	"strconv"
	"strings"
)

// Sink receives the parsed telemetry of one session.
type Sink interface {
	// Cost adds usd to the session's cost; cumulative: usd is the running
	// total instead of an increment.
	Cost(session string, usd float64, cumulative bool)
	// Tokens is like Cost for input/output tokens (cache tokens excluded).
	Tokens(session string, in, out int64, cumulative bool)
	ToolDecision(session, tool, decision, source string)
	APIError(session, message string)
}

// Handler serves /v1/metrics and /v1/logs. Resolve maps a payload's
// attributes (resource and data point/record merged) to a bc session id,
// returning "" when it is unknown (the data is dropped).
type Handler struct {
	Sink    Sink
	Resolve func(attrs map[string]string) string
}

// SessionAttr is the resource attribute bc sets (OTEL_RESOURCE_ATTRIBUTES)
// on the sessions it launches.
const SessionAttr = "bc.session_id"

func (h *Handler) ServeHTTP(w http.ResponseWriter, r *http.Request) {
	if r.Method != http.MethodPost {
		http.Error(w, "method not allowed", http.StatusMethodNotAllowed)
		return
	}
	body, err := io.ReadAll(http.MaxBytesReader(w, r.Body, 8<<20))
	if err != nil {
		http.Error(w, err.Error(), http.StatusBadRequest)
		return
	}
	switch r.URL.Path {
	case "/v1/metrics":
		err = h.metrics(body)
	case "/v1/logs":
		err = h.logs(body)
	case "/v1/traces":
		// Not used: accept and ignore.
	default:
		http.NotFound(w, r)
		return
	}
	if err != nil {
		http.Error(w, err.Error(), http.StatusBadRequest)
		return
	}
	w.Header().Set("Content-Type", "application/json")
	_, _ = w.Write([]byte("{}"))
}

type kv struct {
	Key   string `json:"key"`
	Value struct {
		String *string  `json:"stringValue"`
		Int    *flexInt `json:"intValue"`
		Double *float64 `json:"doubleValue"`
		Bool   *bool    `json:"boolValue"`
	} `json:"value"`
}

// flexInt decodes an int64 sent as a JSON string (OTLP) or number.
type flexInt int64

func (f *flexInt) UnmarshalJSON(b []byte) error {
	n, err := strconv.ParseFloat(strings.Trim(string(b), `"`), 64)
	*f = flexInt(n)
	return err
}

func attrs(list []kv, into map[string]string) map[string]string {
	if into == nil {
		into = map[string]string{}
	}
	for _, a := range list {
		switch v := a.Value; {
		case v.String != nil:
			into[a.Key] = *v.String
		case v.Int != nil:
			into[a.Key] = strconv.FormatInt(int64(*v.Int), 10)
		case v.Double != nil:
			into[a.Key] = strconv.FormatFloat(*v.Double, 'f', -1, 64)
		case v.Bool != nil:
			into[a.Key] = strconv.FormatBool(*v.Bool)
		}
	}
	return into
}

func merge(base map[string]string, list []kv) map[string]string {
	m := make(map[string]string, len(base)+len(list))
	for k, v := range base {
		m[k] = v
	}
	return attrs(list, m)
}

type resource struct {
	Resource struct {
		Attributes []kv `json:"attributes"`
	} `json:"resource"`
}

type point struct {
	Attributes []kv     `json:"attributes"`
	AsInt      *flexInt `json:"asInt"`
	AsDouble   *float64 `json:"asDouble"`
}

func (p point) value() float64 {
	switch {
	case p.AsDouble != nil:
		return *p.AsDouble
	case p.AsInt != nil:
		return float64(*p.AsInt)
	}
	return 0
}

type metric struct {
	Name string `json:"name"`
	Sum  *struct {
		DataPoints  []point `json:"dataPoints"`
		Temporality int     `json:"aggregationTemporality"` // 1 delta, 2 cumulative
	} `json:"sum"`
	Gauge *struct {
		DataPoints []point `json:"dataPoints"`
	} `json:"gauge"`
}

func (h *Handler) metrics(body []byte) error {
	var req struct {
		ResourceMetrics []struct {
			resource
			ScopeMetrics []struct {
				Metrics []metric `json:"metrics"`
			} `json:"scopeMetrics"`
		} `json:"resourceMetrics"`
	}
	if err := json.Unmarshal(body, &req); err != nil {
		return err
	}
	for _, rm := range req.ResourceMetrics {
		res := attrs(rm.Resource.Attributes, nil)
		for _, sm := range rm.ScopeMetrics {
			for _, m := range sm.Metrics {
				var pts []point
				cumulative := false
				switch {
				case m.Sum != nil:
					pts, cumulative = m.Sum.DataPoints, m.Sum.Temporality == 2
				case m.Gauge != nil:
					pts, cumulative = m.Gauge.DataPoints, true
				}
				for _, p := range pts {
					a := merge(res, p.Attributes)
					id := h.Resolve(a)
					if id == "" {
						continue
					}
					switch m.Name {
					case "claude_code.cost.usage":
						h.Sink.Cost(id, p.value(), cumulative)
					case "claude_code.token.usage":
						switch a["type"] {
						case "input":
							h.Sink.Tokens(id, int64(p.value()), 0, cumulative)
						case "output":
							h.Sink.Tokens(id, 0, int64(p.value()), cumulative)
						}
					}
				}
			}
		}
	}
	return nil
}

func (h *Handler) logs(body []byte) error {
	var req struct {
		ResourceLogs []struct {
			resource
			ScopeLogs []struct {
				LogRecords []struct {
					Body struct {
						String string `json:"stringValue"`
					} `json:"body"`
					Attributes []kv `json:"attributes"`
				} `json:"logRecords"`
			} `json:"scopeLogs"`
		} `json:"resourceLogs"`
	}
	if err := json.Unmarshal(body, &req); err != nil {
		return err
	}
	for _, rl := range req.ResourceLogs {
		res := attrs(rl.Resource.Attributes, nil)
		for _, sl := range rl.ScopeLogs {
			for _, rec := range sl.LogRecords {
				a := merge(res, rec.Attributes)
				name := a["event.name"]
				if name == "" {
					name = rec.Body.String
				}
				name = strings.TrimPrefix(name, "claude_code.")
				id := ""
				switch name {
				case "tool_decision", "api_error":
					if id = h.Resolve(a); id == "" {
						continue
					}
				default:
					continue
				}
				if name == "tool_decision" {
					h.Sink.ToolDecision(id, a["tool_name"], a["decision"], a["source"])
					continue
				}
				msg := a["error"]
				if msg == "" {
					msg = "API error"
				}
				if s := a["status_code"]; s != "" && s != "undefined" {
					msg += " (status " + s + ")"
				}
				h.Sink.APIError(id, msg)
			}
		}
	}
	return nil
}

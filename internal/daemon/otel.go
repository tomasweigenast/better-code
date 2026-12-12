package daemon

import (
	"encoding/json"
	"net"
	"net/http"
	"strings"
	"time"

	"github.com/tomasweigenast/better-code/internal/agent"
	"github.com/tomasweigenast/better-code/internal/events"
	"github.com/tomasweigenast/better-code/internal/globalcfg"
	"github.com/tomasweigenast/better-code/internal/live"
	"github.com/tomasweigenast/better-code/internal/otel"
)

// ToolDecisionEvent is the bus event for a telemetry tool decision that a
// person made (or a rejection): config-approved calls stay out of the feed.
const ToolDecisionEvent = "bc.tool_decision"

// otelURL starts (once) the localhost OTLP receiver and returns its URL, or
// "" when telemetry is disabled or the listener cannot start.
func (d *Daemon) otelURL() string {
	if cfg, err := globalcfg.Load(); err == nil && !cfg.Telemetry {
		return ""
	}
	d.otelOnce.Do(func() {
		ln, err := net.Listen("tcp", "127.0.0.1:0")
		if err != nil {
			d.log.Warn("telemetry disabled", "err", err)
			return
		}
		h := &otel.Handler{Sink: otelSink{d}, Resolve: d.resolveOTel}
		srv := &http.Server{Handler: h, ReadHeaderTimeout: 10 * time.Second}
		go func() { _ = srv.Serve(ln) }()
		d.otelAddr = "http://" + ln.Addr().String()
	})
	return d.otelAddr
}

// otelEnv returns the environment that makes a claude session export
// telemetry to url, or nil when the user already configured OpenTelemetry.
func otelEnv(environ []string, url, session string) []string {
	if url == "" {
		return nil
	}
	for _, kv := range environ {
		if strings.HasPrefix(kv, "OTEL_") || strings.HasPrefix(kv, "CLAUDE_CODE_ENABLE_TELEMETRY=") {
			return nil
		}
	}
	return []string{
		"CLAUDE_CODE_ENABLE_TELEMETRY=1",
		"OTEL_METRICS_EXPORTER=otlp",
		"OTEL_LOGS_EXPORTER=otlp",
		"OTEL_EXPORTER_OTLP_PROTOCOL=http/json",
		"OTEL_EXPORTER_OTLP_ENDPOINT=" + url,
		"OTEL_METRIC_EXPORT_INTERVAL=5000",
		"OTEL_LOGS_EXPORT_INTERVAL=2000",
		"OTEL_RESOURCE_ATTRIBUTES=" + otel.SessionAttr + "=" + session,
	}
}

// resolveOTel maps telemetry attributes to a bc session: the resource
// attribute bc sets, else Claude's session.id as seen in hook payloads.
func (d *Daemon) resolveOTel(a map[string]string) string {
	if id := a[otel.SessionAttr]; id != "" {
		return id
	}
	if v, ok := d.claudeIDs.Load(a["session.id"]); ok {
		return v.(string)
	}
	return ""
}

// noteClaudeID remembers which bc session a Claude session id belongs to.
func (d *Daemon) noteClaudeID(bcID string, payload json.RawMessage) {
	var p struct {
		SessionID string `json:"session_id"`
	}
	if json.Unmarshal(payload, &p) == nil && p.SessionID != "" {
		d.claudeIDs.Store(p.SessionID, bcID)
		// /clear starts a new claude session: resume that one from now on.
		d.updateSaved(bcID, func(r *savedSession) bool {
			if r.ClaudeID == p.SessionID {
				return false
			}
			r.ClaudeID = p.SessionID
			return true
		})
	}
}

type otelSink struct{ d *Daemon }

func (s otelSink) Cost(id string, usd float64, cum bool)     { s.d.Live.AddCost(id, usd, cum) }
func (s otelSink) Tokens(id string, in, out int64, cum bool) { s.d.Live.AddTokens(id, in, out, cum) }

func (s otelSink) ToolDecision(id, tool, decision, source string) {
	s.d.Live.SetDecision(id, live.ToolDecision{Tool: tool, Decision: decision, Source: source})
	if decision == "accept" && source == "config" {
		return
	}
	b, _ := json.Marshal(map[string]string{"tool": tool, "decision": decision, "source": source})
	s.d.Bus.Publish(events.Event{Time: time.Now(), SessionID: id, Name: ToolDecisionEvent, Payload: b})
}

// APIError feeds the existing API error alert: a Notification event flagged
// bc_api_error, once per turn.
func (s otelSink) APIError(id, msg string) {
	if !s.d.Live.APIError(id, msg) {
		return
	}
	go s.d.stageStalled(id, msg, agent.IsUsageLimit(msg))
	b, _ := json.Marshal(map[string]any{"message": msg, "notification_type": "api_error", "bc_api_error": true})
	e := events.Event{Time: time.Now(), SessionID: id, Name: "Notification", Payload: b}
	s.d.appendLog(e)
	s.d.Bus.Publish(e)
}

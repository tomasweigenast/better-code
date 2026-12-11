package agent

import (
	"encoding/json"
	"strings"

	"github.com/tomasweigenast/better-code/internal/tlog"
)

// renderCodex converts public codex exec --json events to transcript entries.
func renderCodex(s *backendStream, line []byte) {
	var event struct {
		Type  string `json:"type"`
		Error struct {
			Message string `json:"message"`
		} `json:"error"`
		Item struct {
			ID               string          `json:"id"`
			Type             string          `json:"type"`
			Text             string          `json:"text"`
			Command          string          `json:"command"`
			AggregatedOutput string          `json:"aggregated_output"`
			ExitCode         *int            `json:"exit_code"`
			Status           string          `json:"status"`
			Server           string          `json:"server"`
			Tool             string          `json:"tool"`
			Arguments        json.RawMessage `json:"arguments"`
		} `json:"item"`
	}
	if json.Unmarshal(line, &event) != nil {
		return
	}
	item := event.Item
	switch event.Type {
	case "thread.started":
		s.emit(tlog.Entry{Kind: tlog.KindPhase, Text: "Codex session started"})
	case "turn.started":
		s.emit(tlog.Entry{Kind: tlog.KindPhase, Text: "Waiting for Codex"})
	case "turn.failed":
		s.failure = event.Error.Message
		if s.failure == "" {
			s.failure = "Codex turn failed"
		}
	case "item.started":
		switch item.Type {
		case "command_execution":
			s.emit(tlog.Entry{Kind: tlog.KindTool, ID: item.ID, Tool: "Bash", Text: item.Command})
		case "mcp_tool_call":
			name := item.Server + "/" + item.Tool
			s.emit(tlog.Entry{Kind: tlog.KindTool, ID: item.ID, Tool: name, Text: name, Input: tlog.Truncate(string(item.Arguments), tlog.OutputMax)})
		}
	case "item.completed":
		switch item.Type {
		case "agent_message":
			if text := strings.TrimSpace(item.Text); text != "" {
				s.lastMessage = text
				s.emit(tlog.Entry{Kind: tlog.KindAgent, Text: text})
			}
		case "command_execution", "mcp_tool_call":
			failed := item.Status == "failed" || (item.ExitCode != nil && *item.ExitCode != 0)
			s.emit(tlog.Entry{Kind: tlog.KindResult, ID: item.ID, Error: failed,
				Output: tlog.Truncate(item.AggregatedOutput, tlog.OutputMax)})
		}
	}
}

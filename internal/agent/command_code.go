package agent

import (
	"encoding/json"
	"strings"

	"github.com/tomasweigenast/better-code/internal/tlog"
)

func renderCommandCode(s *backendStream, line []byte) {
	var frame struct {
		Type  string `json:"type"`
		Event struct {
			Type        string `json:"type"`
			Model       string `json:"model"`
			Tool        string `json:"toolName"`
			Description string `json:"description"`
			Content     []struct {
				Type string `json:"type"`
				Text string `json:"text"`
			} `json:"content"`
		} `json:"event"`
	}
	if json.Unmarshal(line, &frame) != nil || frame.Type != "event" {
		return
	}
	ev := frame.Event
	var entry tlog.Entry
	switch ev.Type {
	case "model_request_start":
		entry = tlog.Entry{Kind: tlog.KindPhase, Text: "Waiting for " + ev.Model}
	case "tool_running":
		description := ev.Description
		if description == "" {
			description = ev.Tool
		}
		entry = tlog.Entry{Kind: tlog.KindTool, Tool: ev.Tool, Text: description}
	case "message_end":
		var parts []string
		for _, block := range ev.Content {
			if block.Type == "text" && strings.TrimSpace(block.Text) != "" {
				parts = append(parts, block.Text)
			}
		}
		if len(parts) == 0 {
			return
		}
		s.lastMessage = strings.TrimSpace(strings.Join(parts, "\n"))
		entry = tlog.Entry{Kind: tlog.KindAgent, Text: s.lastMessage}
	default:
		return
	}
	s.emit(entry)
}

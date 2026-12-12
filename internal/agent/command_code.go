package agent

import (
	"encoding/json"
	"strings"

	"github.com/tomasweigenast/better-code/internal/tlog"
)

type commandCodeTranscript struct {
	model  string
	queued map[string]json.RawMessage
}

func (c *commandCodeTranscript) render(s *backendStream, line []byte) {
	type textBlock struct {
		Type string `json:"type"`
		Text string `json:"text"`
	}
	var frame struct {
		Type  string `json:"type"`
		Event struct {
			Type        string          `json:"type"`
			Model       string          `json:"model"`
			Tool        string          `json:"toolName"`
			ID          string          `json:"toolCallId"`
			Input       json.RawMessage `json:"input"`
			Description string          `json:"description"`
			Content     []textBlock     `json:"content"`
			Result      []textBlock     `json:"result"`
			Error       string          `json:"error"`
			HookOutput  string          `json:"hookOutput"`
		} `json:"event"`
	}
	if json.Unmarshal(line, &frame) != nil || frame.Type != "event" {
		return
	}
	ev := frame.Event
	var entry tlog.Entry
	switch ev.Type {
	case "model_request_start":
		if ev.Model == "" || ev.Model == c.model {
			return
		}
		c.model = ev.Model
		entry = tlog.Entry{Kind: tlog.KindPhase, Text: "Model: " + ev.Model}
	case "tool_queued":
		if ev.ID != "" && len(ev.Input) > 0 && string(ev.Input) != "null" {
			if c.queued == nil {
				c.queued = make(map[string]json.RawMessage)
			}
			c.queued[ev.ID] = ev.Input
		}
		return
	case "tool_denied", "tool_hook_blocked":
		input := c.queued[ev.ID]
		delete(c.queued, ev.ID)
		reason := firstNonEmpty(ev.HookOutput, ev.Error, "denied by Command Code")
		name := commandCodeTool(ev.Tool)
		s.emit(tlog.Entry{Kind: tlog.KindTool, ID: ev.ID, Tool: name, Text: toolLine(name, input), Input: toolInput(input)})
		entry = tlog.Entry{Kind: tlog.KindResult, ID: ev.ID, Error: true, Output: tlog.Truncate(reason, tlog.OutputMax)}
	case "turn_end":
		clear(c.queued)
		return
	case "tool_running":
		raw := c.queued[ev.ID]
		delete(c.queued, ev.ID)
		name := commandCodeTool(ev.Tool)
		description, input := ev.Description, toolInput(raw)
		if description == "" || description == ev.Tool {
			description = toolLine(name, raw)
		}
		entry = tlog.Entry{Kind: tlog.KindTool, ID: ev.ID, Tool: name, Text: description, Input: input}
	case "tool_completed":
		var parts []string
		for _, block := range ev.Result {
			if block.Type == "text" {
				parts = append(parts, block.Text)
			}
		}
		entry = tlog.Entry{Kind: tlog.KindResult, ID: ev.ID, Output: tlog.Truncate(strings.Join(parts, "\n"), tlog.OutputMax)}
	case "tool_errored":
		entry = tlog.Entry{Kind: tlog.KindResult, ID: ev.ID, Error: true, Output: tlog.Truncate(ev.Error, tlog.OutputMax)}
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

// commandCodeTool maps Command Code's tool names to the ones the transcript
// (and its bc-command detection) knows from Claude.
func commandCodeTool(name string) string {
	switch name {
	case "shell_command":
		return "Bash"
	case "read_file":
		return "Read"
	case "write_file":
		return "Write"
	case "edit_file":
		return "Edit"
	case "grep":
		return "Grep"
	}
	return name
}

func firstNonEmpty(vals ...string) string {
	for _, v := range vals {
		if v != "" {
			return v
		}
	}
	return ""
}

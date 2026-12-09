package agent

import (
	"bufio"
	"encoding/json"
	"io"
	"strings"

	"github.com/tomasweigenast/better-code/internal/tlog"
)

// streamEvent is the part of a `claude -p --output-format stream-json` line
// that bc reads.
type streamEvent struct {
	Type    string `json:"type"`
	Subtype string `json:"subtype"`
	Message struct {
		Content []struct {
			Type      string          `json:"type"`
			Text      string          `json:"text"`
			ID        string          `json:"id"`
			Name      string          `json:"name"`
			Input     json.RawMessage `json:"input"`
			ToolUseID string          `json:"tool_use_id"`
			Content   json.RawMessage `json:"content"`
			IsError   bool            `json:"is_error"`
		} `json:"content"`
	} `json:"message"`
	Result  string `json:"result"`
	IsError bool   `json:"is_error"`
}

// renderStream reads claude's stream-json output, writes the transcript to w
// (agent text, tool calls and their results; readable text when w is not a
// tlog.Sink) and returns the final answer. Lines that are not
// stream-json (an older claude, a fake in tests) are passed through as
// output and, without a result event, become the answer.
func renderStream(r io.Reader, w io.Writer) (answer string, failed bool, err error) {
	if w == nil {
		w = io.Discard
	}
	sc := bufio.NewScanner(r)
	sc.Buffer(make([]byte, 64*1024), 16*1024*1024)
	var plain strings.Builder
	gotResult := false
	for sc.Scan() {
		line := sc.Bytes()
		var ev streamEvent
		if len(line) == 0 || line[0] != '{' || json.Unmarshal(line, &ev) != nil || ev.Type == "" {
			plain.Write(line)
			plain.WriteByte('\n')
			tlog.Emit(w, tlog.Entry{Kind: tlog.KindOutput, Text: string(line) + "\n"})
			continue
		}
		switch ev.Type {
		case "assistant":
			for _, c := range ev.Message.Content {
				switch c.Type {
				case "text":
					if t := strings.TrimSpace(c.Text); t != "" {
						tlog.Emit(w, tlog.Entry{Kind: tlog.KindAgent, Text: t})
					}
				case "tool_use":
					tlog.Emit(w, tlog.Entry{Kind: tlog.KindTool, Tool: c.Name, ID: c.ID,
						Text: toolLine(c.Name, c.Input), Input: toolInput(c.Input)})
				}
			}
		case "user":
			for _, c := range ev.Message.Content {
				if c.Type == "tool_result" {
					tlog.Emit(w, tlog.Entry{Kind: tlog.KindResult, ID: c.ToolUseID, Error: c.IsError,
						Output: tlog.Truncate(resultText(c.Content), tlog.OutputMax)})
				}
			}
		case "result":
			gotResult = true
			answer, failed = ev.Result, ev.IsError
		}
	}
	if !gotResult {
		answer = plain.String()
	}
	return strings.TrimSpace(answer), failed, sc.Err()
}

var toolKeys = []string{"command", "file_path", "path", "pattern", "url", "description", "prompt"}

// toolLine summarises a tool call: its name and the most telling input.
func toolLine(name string, input json.RawMessage) string {
	var in map[string]any
	_ = json.Unmarshal(input, &in)
	for _, k := range toolKeys {
		if s, ok := in[k].(string); ok && s != "" {
			s = strings.Join(strings.Fields(s), " ")
			if len(s) > 140 {
				s = s[:137] + "..."
			}
			return name + ": " + s
		}
	}
	return name
}

// toolInput is a tool call's full input: its most telling field, or the JSON.
func toolInput(input json.RawMessage) string {
	var in map[string]any
	_ = json.Unmarshal(input, &in)
	for _, k := range toolKeys {
		if s, ok := in[k].(string); ok && s != "" {
			return tlog.Truncate(s, tlog.OutputMax)
		}
	}
	if len(input) == 0 || string(input) == "{}" || string(input) == "null" {
		return ""
	}
	return tlog.Truncate(string(input), tlog.OutputMax)
}

// resultText flattens a tool_result content: a string or a list of blocks.
func resultText(raw json.RawMessage) string {
	var s string
	if json.Unmarshal(raw, &s) == nil {
		return s
	}
	var blocks []struct {
		Type string `json:"type"`
		Text string `json:"text"`
	}
	if json.Unmarshal(raw, &blocks) != nil {
		return string(raw)
	}
	var b strings.Builder
	for _, x := range blocks {
		if x.Text != "" {
			if b.Len() > 0 {
				b.WriteByte('\n')
			}
			b.WriteString(x.Text)
		} else if x.Type != "" {
			b.WriteString("[" + x.Type + "]")
		}
	}
	return b.String()
}

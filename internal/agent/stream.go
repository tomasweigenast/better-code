package agent

import (
	"bufio"
	"encoding/json"
	"fmt"
	"io"
	"strings"
)

// streamEvent is the part of a `claude -p --output-format stream-json` line
// that bc reads.
type streamEvent struct {
	Type    string `json:"type"`
	Subtype string `json:"subtype"`
	Message struct {
		Content []struct {
			Type  string          `json:"type"`
			Text  string          `json:"text"`
			Name  string          `json:"name"`
			Input json.RawMessage `json:"input"`
		} `json:"content"`
	} `json:"message"`
	Result  string `json:"result"`
	IsError bool   `json:"is_error"`
}

// renderStream reads claude's stream-json output, writes a readable live log
// to w (assistant text and one line per tool call) and returns the final
// answer. Lines that are not stream-json (an older claude, a fake in tests)
// are passed through and, without a result event, become the answer.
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
			fmt.Fprintf(w, "%s\n", line)
			continue
		}
		switch ev.Type {
		case "assistant":
			for _, c := range ev.Message.Content {
				switch c.Type {
				case "text":
					if t := strings.TrimSpace(c.Text); t != "" {
						fmt.Fprintf(w, "%s\n", t)
					}
				case "tool_use":
					fmt.Fprintf(w, "  → %s\n", toolLine(c.Name, c.Input))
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

// toolLine summarises a tool call: its name and the most telling input.
func toolLine(name string, input json.RawMessage) string {
	var in map[string]any
	_ = json.Unmarshal(input, &in)
	for _, k := range []string{"command", "file_path", "path", "pattern", "url", "description", "prompt"} {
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

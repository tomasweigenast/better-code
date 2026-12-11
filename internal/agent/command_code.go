package agent

import (
	"bytes"
	"encoding/json"
	"io"
	"strings"
	"sync"

	"github.com/tomasweigenast/better-code/internal/tlog"
)

// commandCodeStream renders selected Command Code NDJSON events as they arrive.
// The final answer is still extracted according to the backend's response spec.
type commandCodeStream struct {
	out         io.Writer
	mu          sync.Mutex // stdout and stderr share the transcript
	pending     []byte
	lastMessage string
}

func (s *commandCodeStream) Write(p []byte) (int, error) {
	size := len(p)
	for len(p) > 0 {
		end := bytes.IndexByte(p, '\n')
		if end < 0 {
			s.pending = append(s.pending, p...)
			break
		}
		if len(s.pending) == 0 {
			s.render(p[:end])
		} else {
			s.pending = append(s.pending, p[:end]...)
			s.render(s.pending)
			s.pending = s.pending[:0]
		}
		p = p[end+1:]
	}
	return size, nil
}

func (s *commandCodeStream) render(line []byte) {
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
	s.mu.Lock()
	defer s.mu.Unlock()
	tlog.Emit(s.out, entry)
}

type commandCodeStderr struct{ stream *commandCodeStream }

func (w commandCodeStderr) Write(p []byte) (int, error) {
	w.stream.mu.Lock()
	defer w.stream.mu.Unlock()
	return w.stream.out.Write(p)
}

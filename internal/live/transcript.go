package live

import (
	"bytes"
	"encoding/json"
	"io"
	"os"
)

// maxTail is the most transcript bytes read in one pass (a resumed session
// can have a huge transcript: only its tail matters).
const maxTail = 8 << 20

// Tail reads the session's transcript from where the last call stopped and
// applies TodoWrite progress, model and token usage. Errors are ignored: the
// transcript is a best-effort source.
func (t *Tracker) Tail(id string) {
	t.mu.Lock()
	e, ok := t.s[id]
	if !ok || e.Transcript == "" {
		t.mu.Unlock()
		return
	}
	path, off := e.Transcript, e.offset
	t.mu.Unlock()

	f, err := os.Open(path)
	if err != nil {
		return
	}
	defer f.Close()
	fi, err := f.Stat()
	if err != nil {
		return
	}
	size := fi.Size()
	skipPartial := false
	if size < off { // rewritten
		off = 0
	}
	if size-off > maxTail {
		off, skipPartial = size-maxTail, true
	}
	if size == off {
		return
	}
	buf := make([]byte, size-off)
	if _, err := f.ReadAt(buf, off); err != nil && err != io.EOF {
		return
	}

	t.mu.Lock()
	defer t.mu.Unlock()
	e, ok = t.s[id]
	if !ok || e.Transcript != path {
		return
	}
	if skipPartial {
		e.partial = nil
		if i := bytes.IndexByte(buf, '\n'); i >= 0 {
			buf = buf[i+1:]
		}
	}
	data := append(e.partial, buf...)
	last := bytes.LastIndexByte(data, '\n')
	e.offset = size
	if last < 0 {
		e.partial = data
		return
	}
	e.partial = append([]byte(nil), data[last+1:]...)
	for _, line := range bytes.Split(data[:last], []byte{'\n'}) {
		e.applyLine(line)
	}
}

type transcriptLine struct {
	Type    string `json:"type"`
	Message struct {
		Model   string `json:"model"`
		Content json.RawMessage
		Usage   *struct {
			Input       int64 `json:"input_tokens"`
			Output      int64 `json:"output_tokens"`
			CacheCreate int64 `json:"cache_creation_input_tokens"`
			CacheRead   int64 `json:"cache_read_input_tokens"`
		} `json:"usage"`
	} `json:"message"`
}

type contentBlock struct {
	Type  string `json:"type"`
	Name  string `json:"name"`
	Input struct {
		Todos []struct {
			Content    string `json:"content"`
			Status     string `json:"status"`
			ActiveForm string `json:"activeForm"`
		} `json:"todos"`
	} `json:"input"`
}

func (e *entry) applyLine(line []byte) {
	if len(bytes.TrimSpace(line)) == 0 {
		return
	}
	var l transcriptLine
	if json.Unmarshal(line, &l) != nil || l.Type != "assistant" {
		return
	}
	if l.Message.Model != "" && e.Model == "" {
		e.Model = l.Message.Model
	}
	if u := l.Message.Usage; u != nil {
		e.InputTokens += u.Input + u.CacheCreate + u.CacheRead
		e.OutputTokens += u.Output
	}
	var blocks []contentBlock
	if json.Unmarshal(l.Message.Content, &blocks) != nil {
		return
	}
	for _, b := range blocks {
		if b.Type != "tool_use" || b.Name != "TodoWrite" {
			continue
		}
		td := &Todos{Total: len(b.Input.Todos)}
		for _, it := range b.Input.Todos {
			switch it.Status {
			case "completed":
				td.Done++
			case "in_progress":
				if td.Current == "" {
					td.Current = it.ActiveForm
					if td.Current == "" {
						td.Current = it.Content
					}
				}
			}
		}
		e.Todos = td
	}
}

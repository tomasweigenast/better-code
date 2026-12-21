// Package ipc defines the wire protocol between the bc CLI and the daemon.
//
// Every connection starts with one JSON request line and one JSON response
// line. For op "attach" the connection then switches to binary frames.
package ipc

import (
	"bufio"
	"encoding/binary"
	"encoding/json"
	"fmt"
	"io"
	"os"
	"path/filepath"

	"github.com/tomasweigenast/better-code/internal/session"
)

const (
	OpLs     = "ls"
	OpNew    = "new"
	OpKill   = "kill"
	OpAttach = "attach"
	OpSend   = "send"
	OpHook   = "hook"   // a Claude hook reporting an event
	OpEvents = "events" // stream events as JSON lines
	OpRename = "rename" // ID (id or name) gets Name
	// OpVersion returns the daemon version (and its sessions); OpStop
	// shuts the daemon down (sessions are kept and resumed by the next one).
	OpVersion = "version"
	OpStop    = "stop"

	// OpWorkflow drives the per-project workflow; Request.Action is one of
	// start, approve, reject, status, queue-add, queue-ls.
	OpWorkflow = "workflow"
	// OpPlan drives multi-stage plans; Request.Action is one of submit,
	// start, ls, status, approve, reject, retry, cancel (a plan, or one
	// stage with Stage), switch (Payload a plan.StageEdit), clean, log.
	// ID is the plan id (the main session for submit), Stage the stage.
	OpPlan = "plan"
	// OpDelegate reports a `bc delegate` run (Event bc.delegate or
	// bc.delegate.output, ID the parent session, Payload the notice).
	OpDelegate = "delegate"
	// OpAgents controls the workflow/plan agents bc runs headless: Action
	// ls, stop (ID the agent) or switch (ID the agent, Payload the
	// workflow.AgentSpec that takes over its work).
	OpAgents = "agents"
	// OpAsk serves agent questions: Action ask (Text, ID = asking session,
	// Dir = its cwd, Stage = delegate role; returns the question ID), wait
	// (blocks until question ID is answered; Message = answer), answer
	// (ID, Text) and ls.
	OpAsk = "ask"
	// OpNote serves agent notes (bc note / bc result): Action add (Payload a
	// notes.Note; ID = session, Dir = cwd, Stage = BC_ROLE), ls (Payload a
	// notes.Filter) and get (Text = note id).
	OpNote = "note"
	// OpMemory serves the per-project memory: Action is the operation (status,
	// enable, disable, search, get, ls, add, update, rm, pin, propose, edit,
	// approve, reject, pending, activity, context), Payload its arguments and
	// Dir the caller's directory (the project); ID is the session, Stage the
	// BC_ROLE. The reply's Output is the JSON result.
	OpMemory = "memory"
)

// EventStatusLine is the OpHook event `bc statusline` reports (Payload is
// Claude Code's statusLine JSON). It only feeds live state.
const EventStatusLine = "bc.statusline"

type Request struct {
	Op      string          `json:"op"`
	ID      string          `json:"id,omitempty"`
	Dir     string          `json:"dir,omitempty"`
	Name    string          `json:"name,omitempty"` // session name (new, rename)
	Command []string        `json:"command,omitempty"`
	Text    string          `json:"text,omitempty"`
	Enter   bool            `json:"enter,omitempty"`
	Event   string          `json:"event,omitempty"`
	Action  string          `json:"action,omitempty"`
	Stage   string          `json:"stage,omitempty"`
	Payload json.RawMessage `json:"payload,omitempty"`
	Rows    uint16          `json:"rows,omitempty"`
	Cols    uint16          `json:"cols,omitempty"`
}

type Response struct {
	OK       bool           `json:"ok"`
	Error    string         `json:"error,omitempty"`
	ID       string         `json:"id,omitempty"`
	Sessions []session.Info `json:"sessions,omitempty"`
	// Message is human-readable output of workflow operations.
	Message string `json:"message,omitempty"`
	// Output is printed to stdout by `bc hook` (a hook decision), if set.
	Output json.RawMessage `json:"output,omitempty"`
	// Version is the daemon's bc version (OpVersion).
	Version string `json:"version,omitempty"`
}

// Frame types for attached connections.
const (
	FrameData   byte = 'd' // payload: raw terminal bytes (both directions)
	FrameResize byte = 'r' // client->daemon: rows(2) cols(2)
	FrameExit   byte = 'x' // daemon->client: process exited
)

func WriteFrame(w io.Writer, typ byte, payload []byte) error {
	hdr := make([]byte, 5)
	hdr[0] = typ
	binary.BigEndian.PutUint32(hdr[1:], uint32(len(payload)))
	if _, err := w.Write(append(hdr, payload...)); err != nil {
		return err
	}
	return nil
}

func ReadFrame(r io.Reader) (byte, []byte, error) {
	hdr := make([]byte, 5)
	if _, err := io.ReadFull(r, hdr); err != nil {
		return 0, nil, err
	}
	n := binary.BigEndian.Uint32(hdr[1:])
	if n > 16<<20 {
		return 0, nil, fmt.Errorf("frame too large: %d", n)
	}
	payload := make([]byte, n)
	if _, err := io.ReadFull(r, payload); err != nil {
		return 0, nil, err
	}
	return hdr[0], payload, nil
}

func ResizePayload(rows, cols uint16) []byte {
	b := make([]byte, 4)
	binary.BigEndian.PutUint16(b, rows)
	binary.BigEndian.PutUint16(b[2:], cols)
	return b
}

func ParseResize(b []byte) (rows, cols uint16, ok bool) {
	if len(b) != 4 {
		return 0, 0, false
	}
	return binary.BigEndian.Uint16(b), binary.BigEndian.Uint16(b[2:]), true
}

// Home returns the state directory (~/.better-code, or $BC_HOME).
func Home() string {
	if h := os.Getenv("BC_HOME"); h != "" {
		return h
	}
	h, _ := os.UserHomeDir()
	return filepath.Join(h, ".better-code")
}

func SocketPath() string { return filepath.Join(Home(), "bc.sock") }

// Call sends a request on r/w and decodes the first response line.
func ReadResponse(br *bufio.Reader) (*Response, error) {
	line, err := br.ReadBytes('\n')
	if err != nil {
		return nil, err
	}
	var resp Response
	if err := json.Unmarshal(line, &resp); err != nil {
		return nil, err
	}
	if !resp.OK {
		return &resp, fmt.Errorf("%s", resp.Error)
	}
	return &resp, nil
}

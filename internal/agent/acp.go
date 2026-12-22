package agent

import (
	"bytes"
	"context"
	"encoding/json"
	"fmt"
	"os"
	"path/filepath"
	"slices"
	"strings"
	"sync"
	"time"

	"github.com/tomasweigenast/better-code/internal/tlog"
)

func ValidACPPolicy(policy string) bool {
	return policy == "" || policy == "auto" || policy == "manual" || policy == "strict"
}

type acpMessage struct {
	ID     json.RawMessage `json:"id"`
	Method string          `json:"method"`
	Params json.RawMessage `json:"params"`
	Result json.RawMessage `json:"result"`
	Error  *struct {
		Message string `json:"message"`
	} `json:"error"`
}

type acpTool struct {
	ID     string `json:"toolCallId"`
	Title  string `json:"title"`
	Kind   string `json:"kind"`
	Status string `json:"status"`
	Input  struct {
		Command string `json:"command"`
		Cwd     string `json:"cwd"`
		Path    string `json:"path"`
		File    string `json:"file_path"`
		Async   bool   `json:"run_in_background"`
	} `json:"rawInput"`
	Content json.RawMessage `json:"content"`
}

type acpContent struct {
	Type string `json:"type"`
	Text string `json:"text"`
}

type acpPermission struct {
	Session string  `json:"sessionId"`
	Tool    acpTool `json:"toolCall"`
	Options []struct {
		ID   string `json:"optionId"`
		Kind string `json:"kind"`
	} `json:"options"`
}

type acpDecision struct {
	id     json.RawMessage
	params acpPermission
	allow  bool
	reason string
}

type acpSession struct {
	ID      string `json:"sessionId"`
	Options []struct {
		ID      string `json:"id"`
		Current string `json:"currentValue"`
	} `json:"configOptions"`
}

type acpClient struct {
	wire      *json.Encoder
	incoming  chan acpMessage
	readError chan error
	decisions chan acpDecision
	ctx       context.Context
	session   string
	next      int
	req       Request
	policy    string
	commands  []string
	answer    strings.Builder
	segment   strings.Builder
	pending   sync.WaitGroup
}

func (e Exec) runACP(ctx context.Context, r Request) (string, error) {
	dir, err := filepath.Abs(r.Dir)
	if err != nil {
		return "", err
	}
	r.Dir = dir
	policy := r.ACPPolicy
	if policy == "" {
		policy = e.Spec.ACPPolicy
	}
	if policy == "" {
		policy = "auto"
	}
	if !ValidACPPolicy(policy) {
		return "", fmt.Errorf("invalid ACP policy %q", policy)
	}
	// Keep the process alive long enough to send session/cancel.
	proc, stop := context.WithCancel(context.WithoutCancel(ctx))
	defer stop()
	cmd := agentCommand(proc, true, e.Spec.Command, e.Args(r)...)
	r.Out = tlog.WithPID(r.Out, procID(cmd))
	cmd.Dir, cmd.Env = dir, append(e.env(), r.env()...)
	stderr := &acpStderr{}
	cmd.Stderr = stderr
	stdin, err := cmd.StdinPipe()
	if err != nil {
		return "", err
	}
	stdout, err := cmd.StdoutPipe()
	if err != nil {
		return "", err
	}
	if err := cmd.Start(); err != nil {
		return "", fmt.Errorf("%s: %w", e.ID, err)
	}
	run, cancel := context.WithCancel(ctx)
	c := acpClient{
		wire: json.NewEncoder(stdin), incoming: make(chan acpMessage),
		readError: make(chan error, 1), decisions: make(chan acpDecision),
		ctx: run, req: r, policy: policy, commands: e.Spec.ACPAllowCommands,
	}
	done := make(chan struct{})
	go func() {
		defer close(done)
		decode := json.NewDecoder(stdout)
		for {
			var msg acpMessage
			if err := decode.Decode(&msg); err != nil {
				c.readError <- err
				return
			}
			select {
			case c.incoming <- msg:
			case <-run.Done():
				return
			}
		}
	}()
	watch := make(chan struct{})
	// A stalled writer must also be interrupted when the deadline expires.
	go func() {
		defer close(watch)
		select {
		case <-ctx.Done():
			timer := time.NewTimer(250 * time.Millisecond)
			defer timer.Stop()
			select {
			case <-timer.C:
				stop()
			case <-proc.Done():
			}
		case <-proc.Done():
		}
	}()
	err = c.turn(c.prompt(), e.model(r), e.effort(r), r.Effort != "" || e.Spec.DefaultEffort != "")
	if ctx.Err() != nil {
		if c.session != "" {
			_ = c.send("session/cancel", map[string]any{"sessionId": c.session}, 0)
		}
		err = ctx.Err()
	}
	c.flush()
	cancel()
	c.pending.Wait()
	_ = stdin.Close()
	_ = stdout.Close()
	stop()
	<-done
	<-watch
	_ = cmd.Wait()
	if err != nil {
		if detail := strings.TrimSpace(stderr.String()); detail != "" {
			err = fmt.Errorf("%w (%s)", err, detail)
		}
		err = fmt.Errorf("%s: %w", e.ID, err)
	}
	return strings.TrimSpace(c.answer.String()), err
}

type acpStderr struct{ buf bytes.Buffer }

func (b *acpStderr) String() string { return b.buf.String() }

func (b *acpStderr) Write(p []byte) (int, error) {
	if remaining := tlog.OutputMax - b.buf.Len(); remaining > 0 {
		_, _ = b.buf.Write(p[:min(len(p), remaining)])
	}
	return len(p), nil
}

func (c *acpClient) send(method string, params any, id int) error {
	msg := map[string]any{"jsonrpc": "2.0", "method": method, "params": params}
	if id != 0 {
		msg["id"] = id
	}
	return c.wire.Encode(msg)
}

func (c *acpClient) call(method string, params any, result any) error {
	c.next++
	id := fmt.Sprint(c.next)
	if err := c.send(method, params, c.next); err != nil {
		return err
	}
	for {
		select {
		case <-c.ctx.Done():
			return c.ctx.Err()
		case err := <-c.readError:
			return fmt.Errorf("%s: reading ACP response: %w", method, err)
		case decision := <-c.decisions:
			if err := c.replyPermission(decision); err != nil {
				return err
			}
		case msg := <-c.incoming:
			if msg.Method != "" {
				if err := c.event(msg); err != nil {
					return err
				}
				continue
			}
			if string(msg.ID) != id {
				continue
			}
			if msg.Error != nil {
				return fmt.Errorf("%s: %s", method, msg.Error.Message)
			}
			if len(msg.Result) == 0 || string(msg.Result) == "null" {
				return fmt.Errorf("%s: missing ACP result", method)
			}
			return json.Unmarshal(msg.Result, result)
		}
	}
}

func (c *acpClient) prompt() string {
	prompt := Prompt(c.req)
	if c.req.Role.Name != "tests" || c.policy == "manual" {
		return prompt
	}
	prompt += "\n\nPermisos ACP del paso tests. Para inspeccionar el proyecto usá las herramientas de lectura, " +
		"búsqueda y listado. Las ediciones de archivos *_test.go dentro del worktree tienen aprobación automática."
	if len(c.commands) > 0 {
		prompt += "\nComandos preaprobados desde la raíz del worktree (copiá el comando exacto):"
		for _, cmd := range c.commands {
			prompt += "\n- " + cmd
		}
	}
	if c.policy == "strict" {
		prompt += "\nUsá exclusivamente los comandos preaprobados. " +
			"Si bc note o bc result requieren un comando fuera de esa lista, " +
			"entregá los hallazgos y el RESULTADO en tu respuesta final."
	}
	return prompt
}

func (c *acpClient) turn(prompt, model, effort string, explicitEffort bool) error {
	var hello struct {
		Version int `json:"protocolVersion"`
	}
	if err := c.call("initialize", map[string]any{
		"protocolVersion": 1, "clientCapabilities": map[string]any{},
		"clientInfo": map[string]string{"name": "better-code", "version": "1"},
	}, &hello); err != nil {
		return err
	}
	if hello.Version != 1 {
		return fmt.Errorf("unsupported ACP version %d", hello.Version)
	}
	var session acpSession
	if err := c.call("session/new", map[string]any{
		"cwd": c.req.Dir, "mcpServers": []any{},
	}, &session); err != nil {
		return err
	}
	if session.ID == "" {
		return fmt.Errorf("ACP did not return a session ID")
	}
	c.session = session.ID
	var result json.RawMessage
	if err := c.call("session/set_mode", map[string]any{
		"sessionId": c.session, "modeId": "default",
	}, &result); err != nil {
		return err
	}
	if err := c.configure(&session, "model", model, true); err != nil {
		return err
	}
	if err := c.configure(&session, "effort", effort, explicitEffort); err != nil {
		return err
	}
	var turn struct {
		StopReason string `json:"stopReason"`
	}
	tlog.Emit(c.req.Out, tlog.Entry{Kind: tlog.KindPhase, Text: "Waiting for Command Code"})
	if err := c.call("session/prompt", map[string]any{
		"sessionId": c.session, "prompt": []acpContent{{Type: "text", Text: prompt}},
	}, &turn); err != nil {
		return err
	}
	if turn.StopReason != "end_turn" {
		return fmt.Errorf("ACP turn stopped with %q", turn.StopReason)
	}
	if strings.TrimSpace(c.segment.String()) == "" && strings.TrimSpace(c.answer.String()) == "" {
		return fmt.Errorf("ACP turn finished without an answer")
	}
	return nil
}

func (c *acpClient) configure(session *acpSession, key, value string, required bool) error {
	if value == "" {
		return nil
	}
	for _, opt := range session.Options {
		if opt.ID != key {
			continue
		}
		if opt.Current == value {
			return nil
		}
		err := c.call("session/set_config_option", map[string]any{
			"sessionId": c.session, "configId": key, "value": value,
		}, session)
		if err == nil || required || c.ctx.Err() != nil {
			return err
		}
		tlog.Emit(c.req.Out, tlog.Entry{Kind: tlog.KindBC, Text: "ACP kept its default effort: " + err.Error()})
		return nil
	}
	if required {
		return fmt.Errorf("ACP did not advertise a %s option for %q", key, value)
	}
	return nil
}

func (c *acpClient) event(msg acpMessage) error {
	if msg.Method == "session/update" && len(msg.ID) == 0 {
		return c.update(msg.Params)
	}
	if len(msg.ID) == 0 {
		return nil
	}
	if msg.Method != "session/request_permission" {
		return c.wire.Encode(map[string]any{
			"jsonrpc": "2.0", "id": msg.ID,
			"error": map[string]any{"code": -32601, "message": "ACP client method unavailable"},
		})
	}
	var p acpPermission
	if err := json.Unmarshal(msg.Params, &p); err != nil {
		return fmt.Errorf("invalid ACP permission request: %w", err)
	}
	d := acpDecision{id: msg.ID, params: p}
	if p.Session == "" || p.Session != c.session {
		d.reason = "wrong ACP session"
		return c.replyPermission(d)
	}
	if c.policy != "manual" && c.autoApprove(p.Tool) {
		d.allow, d.reason = true, "configured test permission"
		return c.replyPermission(d)
	}
	if c.policy == "strict" || c.req.ApproveACP == nil || c.option(p, "allow_once") == "" {
		d.reason = "permission not pre-approved"
		return c.replyPermission(d)
	}
	c.pending.Add(1)
	go func() {
		defer c.pending.Done()
		d.allow = c.req.ApproveACP(c.ctx, c.describe(p.Tool))
		d.reason = "user decision"
		select {
		case c.decisions <- d:
		case <-c.ctx.Done():
		}
	}()
	return nil
}

func (c *acpClient) option(p acpPermission, kind string) string {
	for _, opt := range p.Options {
		if opt.Kind == kind && opt.ID != "" {
			return opt.ID
		}
	}
	return ""
}

func (c *acpClient) replyPermission(d acpDecision) error {
	kind := "reject_once"
	if d.allow {
		kind = "allow_once"
	}
	option := c.option(d.params, kind)
	outcome := map[string]string{"outcome": "cancelled"}
	if option != "" {
		outcome = map[string]string{"outcome": "selected", "optionId": option}
	}
	label := "Denied"
	if d.allow && option != "" {
		label = "Approved once"
	}
	tlog.Emit(c.req.Out, tlog.Entry{Kind: tlog.KindBC,
		Text: label + " (" + d.reason + "): " + tlog.Truncate(c.describe(d.params.Tool), tlog.OutputMax), Error: label == "Denied"})
	return c.wire.Encode(map[string]any{
		"jsonrpc": "2.0", "id": d.id, "result": map[string]any{"outcome": outcome},
	})
}

func (c *acpClient) describe(tool acpTool) string {
	if tool.Input.Command != "" {
		return tool.Input.Command + " (cwd " + tool.Input.Cwd + ")"
	}
	if path := tool.file(); path != "" {
		return tool.Kind + " " + path
	}
	return tool.Title
}

func (t acpTool) file() string {
	if t.Input.File != "" {
		return t.Input.File
	}
	return t.Input.Path
}

func (c *acpClient) autoApprove(tool acpTool) bool {
	if c.req.Role.Name != "tests" {
		return false
	}
	switch tool.Kind {
	case "execute":
		cwd, err := filepath.EvalSymlinks(tool.Input.Cwd)
		root, rootErr := filepath.EvalSymlinks(c.req.Dir)
		return err == nil && rootErr == nil && filepath.IsAbs(tool.Input.Cwd) &&
			filepath.Clean(tool.Input.Cwd) == tool.Input.Cwd &&
			cwd == root && !tool.Input.Async && slices.Contains(c.commands, tool.Input.Command)
	case "edit":
		path := tool.file()
		return path != "" && strings.HasSuffix(path, "_test.go") &&
			withinACPWorktree(c.req.Dir, path)
	default:
		return false
	}
}

func withinACPWorktree(root, path string) bool {
	if filepath.Clean(path) != path {
		return false
	}
	if !filepath.IsAbs(path) {
		path = filepath.Join(root, path)
	}
	root, err := filepath.EvalSymlinks(root)
	if err != nil {
		return false
	}
	// Resolve the closest existing ancestor when creating a new test file.
	isNew := false
	for {
		resolved, err := filepath.EvalSymlinks(path)
		if err == nil {
			rel, err := filepath.Rel(root, resolved)
			if err != nil || !filepath.IsLocal(rel) {
				return false
			}
			if isNew {
				info, err := os.Stat(resolved)
				return err == nil && info.IsDir()
			}
			info, err := os.Stat(resolved)
			return err == nil && info.Mode().IsRegular() && strings.HasSuffix(resolved, "_test.go")
		}
		if !os.IsNotExist(err) {
			return false
		}
		if _, err := os.Lstat(path); !os.IsNotExist(err) {
			return false
		}
		parent := filepath.Dir(path)
		if parent == path {
			return false
		}
		path, isNew = parent, true
	}
}

func (c *acpClient) update(raw json.RawMessage) error {
	var params struct {
		Session string `json:"sessionId"`
		Update  struct {
			Type string `json:"sessionUpdate"`
			acpTool
		} `json:"update"`
	}
	if err := json.Unmarshal(raw, &params); err != nil {
		return err
	}
	if params.Session != c.session || c.session == "" {
		return nil
	}
	u := params.Update
	switch u.Type {
	case "agent_message_chunk":
		var content acpContent
		if err := json.Unmarshal(u.Content, &content); err != nil {
			return err
		}
		if content.Type == "text" {
			c.segment.WriteString(content.Text)
		}
	case "tool_call":
		c.flush()
		tlog.Emit(c.req.Out, tlog.Entry{Kind: tlog.KindTool, ID: u.ID, Tool: u.Kind, Text: c.describe(u.acpTool)})
	case "tool_call_update":
		if u.Status != "completed" && u.Status != "failed" {
			break
		}
		var items []struct {
			Content acpContent `json:"content"`
		}
		if len(u.Content) > 0 {
			if err := json.Unmarshal(u.Content, &items); err != nil {
				return err
			}
		}
		var lines []string
		for _, item := range items {
			if item.Content.Type == "text" {
				lines = append(lines, item.Content.Text)
			}
		}
		tlog.Emit(c.req.Out, tlog.Entry{Kind: tlog.KindResult, ID: u.ID,
			Output: tlog.Truncate(strings.Join(lines, "\n"), tlog.OutputMax), Error: u.Status == "failed"})
	}
	return nil
}

func (c *acpClient) flush() {
	text := c.segment.String()
	c.segment.Reset()
	if strings.TrimSpace(text) == "" {
		return
	}
	if c.answer.Len() > 0 {
		c.answer.WriteString("\n\n")
	}
	c.answer.WriteString(text)
	tlog.Emit(c.req.Out, tlog.Entry{Kind: tlog.KindAgent, Text: text})
}

// Package agent runs headless sub-agents on behalf of a Claude session.
package agent

import (
	"bytes"
	"context"
	"fmt"
	"os"
	"os/exec"
	"strings"
)

// Role is a named job a delegated agent can do.
type Role struct {
	Name    string
	System  string   // appended to the agent's system prompt
	Model   string   // default model alias
	Effort  string   // default effort level
	Allowed []string // tool allowlist (claude --allowedTools syntax)
	Edits   bool     // may modify files
}

const findingsFormat = `Formato de salida: una lista de hallazgos, cada uno en una línea con prefijo
RISK (bloqueante: bug, pérdida de datos, seguridad, rotura de contrato),
NIT (menor) o INFO (observación). Incluí archivo:línea y una frase de por qué.
Si no hay nada, respondé exactamente "SIN HALLAZGOS". No edites archivos.
No asumas: si falta contexto, listalo como INFO en vez de inventarlo.`

var readOnly = []string{
	"Read", "Grep", "Glob",
	"Bash(git diff:*)", "Bash(git status:*)", "Bash(git log:*)", "Bash(git show:*)", "Bash(ls:*)",
}

// Roles are the built-in roles.
var Roles = map[string]Role{
	"review": {
		Name: "review", Model: "sonnet", Effort: "high", Allowed: readOnly,
		System: "Sos un revisor de código independiente. Revisá los cambios sin commitear del repo (git diff, git status) " +
			"y el brief. Buscá bugs, casos borde, concurrencia, seguridad, tests faltantes y desvíos del brief.\n" + findingsFormat,
	},
	"tests": {
		Name: "tests", Model: "sonnet", Effort: "medium", Edits: true,
		Allowed: append([]string{"Edit", "Write", "Bash"}, readOnly...),
		System: "Sos un ingeniero de tests. Escribí y ejecutá tests para lo descrito en el brief, siguiendo las convenciones " +
			"del repo. No modifiques código de producción salvo que el brief lo pida; si encontrás un bug, reportalo. " +
			"Terminá con: tests agregados, resultado de la corrida (comando y salida resumida) y bugs encontrados (RISK/NIT/INFO). " +
			"La última línea debe ser exactamente `RESULTADO: OK` si todos los tests pasan o `RESULTADO: FALLA` si alguno falla.",
	},
	"explore": {
		Name: "explore", Model: "sonnet", Effort: "low", Allowed: readOnly,
		System: "Sos un explorador de código de solo lectura. Respondé la pregunta del brief con rutas y líneas concretas, " +
			"de forma breve. No edites nada.",
	},
}

// Request is one delegation.
type Request struct {
	Role   Role
	Brief  string
	Dir    string
	Model  string // overrides Role.Model when set
	Effort string // overrides Role.Effort when set
}

// Backend runs a Request and returns the agent's final answer.
type Backend interface {
	Name() string
	Run(ctx context.Context, r Request) (string, error)
}

// Claude runs `claude -p`.
type Claude struct {
	Bin string // default "claude"
}

func (Claude) Name() string { return "claude" }

// Args builds the claude arguments for r (the brief goes on stdin).
func (c Claude) Args(r Request) []string {
	model, effort := r.Role.Model, r.Role.Effort
	if r.Model != "" {
		model = r.Model
	}
	if r.Effort != "" {
		effort = r.Effort
	}
	args := []string{"-p", "--output-format", "text", "--no-session-persistence",
		"--append-system-prompt", r.Role.System,
		// a delegated agent must not spawn further agents
		"--disallowedTools", "Agent"}
	if model != "" {
		args = append(args, "--model", model)
	}
	if effort != "" {
		args = append(args, "--effort", effort)
	}
	if len(r.Role.Allowed) > 0 {
		args = append(args, "--allowedTools", strings.Join(r.Role.Allowed, ","))
	}
	if r.Role.Edits {
		args = append(args, "--permission-mode", "acceptEdits")
	}
	return args
}

func (c Claude) Run(ctx context.Context, r Request) (string, error) {
	bin := c.Bin
	if bin == "" {
		bin = "claude"
	}
	cmd := exec.CommandContext(ctx, bin, c.Args(r)...)
	cmd.Dir = r.Dir
	cmd.Stdin = strings.NewReader(r.Brief)
	// Drop BC_SESSION_ID so the child's hooks don't report as the parent session.
	for _, e := range os.Environ() {
		if !strings.HasPrefix(e, "BC_SESSION_ID=") {
			cmd.Env = append(cmd.Env, e)
		}
	}
	cmd.Env = append(cmd.Env, "BC_DELEGATED=1")
	var out, errb bytes.Buffer
	cmd.Stdout, cmd.Stderr = &out, &errb
	if err := cmd.Run(); err != nil {
		return out.String(), fmt.Errorf("%s: %w: %s", bin, err, strings.TrimSpace(errb.String()))
	}
	return strings.TrimSpace(out.String()), nil
}

// Backends returns the backend with the given name.
func Backends(name string) (Backend, error) {
	switch name {
	case "", "claude":
		return Claude{}, nil
	}
	return nil, fmt.Errorf("unknown backend %q (available: claude)", name)
}

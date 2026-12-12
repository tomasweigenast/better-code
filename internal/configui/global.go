package configui

import (
	"fmt"
	"strconv"
	"strings"

	"github.com/tomasweigenast/better-code/internal/globalcfg"
)

// GlobalModel is the wizard for the machine-wide settings (bc setup).
type GlobalModel struct {
	*Model
	gbase globalcfg.Config
}

// NewGlobalModel starts the global wizard from the current config.
func NewGlobalModel(cur globalcfg.Config) *GlobalModel {
	on := 0
	if !cur.Dashboard.Enabled {
		on = 1
	}
	g := &GlobalModel{gbase: cur, Model: &Model{fields: []*field{
		{title: "Dashboard web local (lo sirve el daemon)", kind: single,
			options: []string{"sí", "no"},
			hints:   []string{"proyectos, agentes y su salida en vivo en el navegador", "no abrir ningún puerto"},
			cur:     on},
		{title: "Puerto del dashboard", kind: number, input: strconv.Itoa(cur.Dashboard.Port)},
		{title: "Si un agente headless se cuelga o se queda sin uso", kind: single,
			options: stallPolicies,
			hints: []string{"pausa la etapa y te pregunta a qué agente cambiar", "pasa solo al fallback del backend (con el trabajo hecho)",
				"corta el run y lo marca fallido"},
			cur: indexOf(stallPolicies, cur.StallPolicy())},
	}}}
	g.check = func() error { _, err := g.Config(); return err }
	return g
}

// Config builds the resulting global config.
func (g *GlobalModel) Config() (globalcfg.Config, error) {
	cfg := g.gbase
	cfg.Dashboard.Enabled = g.fields[0].cur == 0
	n, err := strconv.Atoi(strings.TrimSpace(g.fields[1].input))
	if err != nil {
		return cfg, fmt.Errorf("puerto: %q no es un número", g.fields[1].input)
	}
	cfg.Dashboard.Port = n
	cfg.OnAgentStall = stallPolicies[g.fields[2].cur]
	return cfg, cfg.Validate()
}

var stallPolicies = []string{"ask", "fallback", "fail"}

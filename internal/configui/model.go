// Package configui is the interactive per-project configuration wizard.
//
// The model is pure (keys in, view out) so it can be tested without a TTY;
// Run wires it to a raw terminal.
package configui

import (
	"fmt"
	"strconv"
	"strings"

	"github.com/tomasweigenast/better-code/internal/workflow"
)

// KeyKind is a decoded key press.
type KeyKind int

const (
	KRune KeyKind = iota
	KUp
	KDown
	KLeft
	KRight
	KEnter
	KBackspace
	KEsc
	KCtrlC
)

type Key struct {
	Kind KeyKind
	Rune rune // for KRune
}

// ParseKeys decodes a chunk of terminal input into keys.
func ParseKeys(b []byte) []Key {
	var keys []Key
	for i := 0; i < len(b); {
		switch c := b[i]; {
		case c == 0x1b:
			if i+2 < len(b) && b[i+1] == '[' {
				switch b[i+2] {
				case 'A':
					keys = append(keys, Key{Kind: KUp})
				case 'B':
					keys = append(keys, Key{Kind: KDown})
				case 'C':
					keys = append(keys, Key{Kind: KRight})
				case 'D':
					keys = append(keys, Key{Kind: KLeft})
				}
				i += 3
				continue
			}
			keys = append(keys, Key{Kind: KEsc})
			i++
		case c == '\r' || c == '\n':
			keys = append(keys, Key{Kind: KEnter})
			i++
		case c == 0x7f || c == 0x08:
			keys = append(keys, Key{Kind: KBackspace})
			i++
		case c == 0x03:
			keys = append(keys, Key{Kind: KCtrlC})
			i++
		case c >= 0x20:
			r := []rune(string(b[i:]))[0]
			keys = append(keys, Key{Kind: KRune, Rune: r})
			i += len(string(r))
		default:
			i++
		}
	}
	return keys
}

type fieldKind int

const (
	multi fieldKind = iota
	single
	number
	text
)

type field struct {
	title   string
	kind    fieldKind
	options []string
	hints   []string
	sel     map[string]bool // multi
	cur     int             // option cursor (multi, single)
	input   string          // number, text
}

// Model is the wizard state.
type Model struct {
	fields    []*field
	idx       int // current field; == len(fields) is the summary
	err       string
	done      bool
	cancelled bool
	base      workflow.Config
	// check validates the answers before the summary can be saved.
	check func() error
}

func set(vals []string) map[string]bool {
	m := map[string]bool{}
	for _, v := range vals {
		m[v] = true
	}
	return m
}

func indexOf(opts []string, v string) int {
	for i, o := range opts {
		if o == v {
			return i
		}
	}
	return 0
}

// NewModel starts the wizard from the current config.
func NewModel(cur workflow.Config) *Model {
	m := &Model{base: cur, fields: workflowFields(cur)}
	m.check = func() error { _, err := m.Config(); return err }
	return m
}

func workflowFields(cur workflow.Config) []*field {
	return []*field{
		{title: "Etapas que corren tras cada turno de Claude (vía bc delegate)", kind: multi,
			options: []string{"review", "tests"},
			hints:   []string{"revisión de código por otro agente (RISK/NIT/INFO)", "escribe y corre tests"},
			sel:     set(cur.Pipeline)},
		{title: "Cuando el pipeline termina", kind: single,
			options: []string{workflow.OnDoneAsk, workflow.OnDoneAuto},
			hints:   []string{"esperar tu OK (Telegram o bc workflow approve)", "aprobar solo si no quedan RISK"},
			cur:     indexOf([]string{workflow.OnDoneAsk, workflow.OnDoneAuto}, cur.OnDone)},
		{title: "Tras la aprobación (en orden)", kind: multi,
			options: []string{"commit", "clear", "next"},
			hints:   []string{"Claude commitea localmente", "/clear del contexto", "pegar el siguiente prompt de la cola"},
			sel:     set(cur.AfterApproval)},
		{title: "Nunca automático (se le avisa a Claude en el prompt de commit)", kind: multi,
			options: []string{"push", "tag", "merge"}, sel: set(cur.Hold)},
		{title: "Rondas máximas de fix antes de pasarte el resultado", kind: number,
			input: strconv.Itoa(cur.Limits.MaxReviewRounds)},
		{title: "Prompt de commit propio (vacío = el de por defecto)", kind: text, input: cur.CommitPrompt},
	}
}

// Done reports that the wizard finished; Cancelled that it ended without saving.
func (m *Model) Done() bool      { return m.done || m.cancelled }
func (m *Model) Cancelled() bool { return m.cancelled }

func (f *field) chosen() []string {
	var out []string
	switch f.kind {
	case multi:
		for _, o := range f.options {
			if f.sel[o] {
				out = append(out, o)
			}
		}
	case single:
		out = []string{f.options[f.cur]}
	}
	return out
}

// Config builds the resulting config.
func (m *Model) Config() (workflow.Config, error) {
	cfg := m.base
	cfg.Pipeline = m.fields[0].chosen()
	cfg.OnDone = m.fields[1].chosen()[0]
	cfg.AfterApproval = m.fields[2].chosen()
	cfg.Hold = m.fields[3].chosen()
	n, err := strconv.Atoi(strings.TrimSpace(m.fields[4].input))
	if err != nil {
		return cfg, fmt.Errorf("rondas: %q no es un número", m.fields[4].input)
	}
	cfg.Limits.MaxReviewRounds = n
	cfg.CommitPrompt = strings.TrimSpace(m.fields[5].input)
	return cfg, cfg.Validate()
}

// Key applies one key press.
func (m *Model) Key(k Key) {
	m.err = ""
	switch k.Kind {
	case KCtrlC, KEsc:
		m.cancelled = true
		return
	case KLeft:
		if m.idx > 0 {
			m.idx--
		}
		return
	}
	if m.idx == len(m.fields) { // summary
		if k.Kind == KEnter {
			if err := m.check(); err != nil {
				m.err = err.Error()
				return
			}
			m.done = true
		}
		return
	}
	f := m.fields[m.idx]
	switch k.Kind {
	case KUp:
		if f.cur > 0 {
			f.cur--
		}
	case KDown:
		if f.cur < len(f.options)-1 {
			f.cur++
		}
	case KRune:
		switch f.kind {
		case multi:
			if k.Rune == ' ' {
				f.sel[f.options[f.cur]] = !f.sel[f.options[f.cur]]
			}
		case number:
			if k.Rune >= '0' && k.Rune <= '9' {
				f.input += string(k.Rune)
			}
		case text:
			f.input += string(k.Rune)
		}
	case KBackspace:
		if r := []rune(f.input); len(r) > 0 {
			f.input = string(r[:len(r)-1])
		}
	case KEnter:
		if f.kind == number {
			if _, err := strconv.Atoi(strings.TrimSpace(f.input)); err != nil {
				m.err = "ingresá un número"
				return
			}
		}
		m.idx++
	}
}

// View renders the current screen. Lines end in \r\n (raw terminal).
func (m *Model) View() string {
	var sb strings.Builder
	line := func(format string, a ...any) { fmt.Fprintf(&sb, format+"\r\n", a...) }
	if m.idx == len(m.fields) {
		line("Resumen")
		for i, f := range m.fields {
			v := strings.Join(f.chosen(), ", ")
			if f.kind == number || f.kind == text {
				v = f.input
			}
			if v == "" {
				v = "(vacío)"
			}
			line("  %d. %s: %s", i+1, strings.SplitN(f.title, " (", 2)[0], v)
		}
		line("")
		line("Enter guarda · ← vuelve · Esc cancela")
	} else {
		f := m.fields[m.idx]
		line("[%d/%d] %s", m.idx+1, len(m.fields), f.title)
		for i, o := range f.options {
			mark := " "
			switch f.kind {
			case multi:
				mark = "[ ]"
				if f.sel[o] {
					mark = "[x]"
				}
			case single:
				mark = "( )"
				if i == f.cur {
					mark = "(•)"
				}
			}
			ptr := "  "
			if i == f.cur {
				ptr = "> "
			}
			hint := ""
			if i < len(f.hints) {
				hint = "  — " + f.hints[i]
			}
			line("%s%s %s%s", ptr, mark, o, hint)
		}
		if f.kind == number || f.kind == text {
			line("> %s_", f.input)
		}
		switch f.kind {
		case multi:
			line("↑/↓ mover · espacio marca · Enter sigue · ← vuelve · Esc cancela")
		case single:
			line("↑/↓ elegir · Enter sigue · ← vuelve · Esc cancela")
		default:
			line("escribí · Enter sigue · ← vuelve · Esc cancela")
		}
	}
	if m.err != "" {
		line("! %s", m.err)
	}
	return sb.String()
}

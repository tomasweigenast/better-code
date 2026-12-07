package ask

import (
	"errors"
	"fmt"
	"sort"
	"strconv"
	"strings"
)

// Question kinds.
const (
	KindInput  = "input"  // free text
	KindSingle = "single" // pick one option (or "other")
	KindMulti  = "multi"  // pick one or more options (and/or "other")
)

// Reply is a structured answer: chosen options (indexes into Options), an
// "other" free-text choice, notes attached to options, and free text (the
// answer of an input question, or a comment on a choice).
type Reply struct {
	Selected []int          `json:"selected,omitempty"`
	Other    string         `json:"other,omitempty"`
	Notes    map[int]string `json:"notes,omitempty"`
	Text     string         `json:"text,omitempty"`
}

// Validate checks a question as asked: choice questions need at least two
// options and a recommended one (agents must always suggest one).
func (q Question) Validate() error {
	if strings.TrimSpace(q.Text) == "" {
		return errors.New("pregunta vacía")
	}
	switch q.Kind {
	case "", KindInput:
		if len(q.Options) > 0 {
			return errors.New("una pregunta de texto libre no lleva opciones (usá --single o --multi)")
		}
		return nil
	case KindSingle, KindMulti:
	default:
		return fmt.Errorf("tipo de pregunta %q (input, single, multi)", q.Kind)
	}
	if len(q.Options) < 2 {
		return errors.New("una pregunta con opciones necesita al menos dos")
	}
	for _, o := range q.Options {
		if strings.TrimSpace(o) == "" {
			return errors.New("opción vacía")
		}
	}
	if q.Recommended < 0 || q.Recommended >= len(q.Options) {
		return errors.New("indicá cuál opción recomendás (--recommended)")
	}
	return nil
}

func (q Question) kind() string {
	if q.Kind == "" {
		return KindInput
	}
	return q.Kind
}

// Render validates r against q and turns it into the text the agent reads.
func (q Question) Render(r Reply) (string, error) {
	r.Other, r.Text = strings.TrimSpace(r.Other), strings.TrimSpace(r.Text)
	if q.kind() == KindInput {
		if r.Text == "" {
			return "", errors.New("respuesta vacía")
		}
		return r.Text, nil
	}
	seen := map[int]bool{}
	var sel []int
	for _, i := range r.Selected {
		if i < 0 || i >= len(q.Options) {
			return "", fmt.Errorf("opción %d inexistente", i+1)
		}
		if !seen[i] {
			seen[i] = true
			sel = append(sel, i)
		}
	}
	sort.Ints(sel)
	n := len(sel)
	if r.Other != "" {
		n++
	}
	switch {
	case n == 0:
		return "", errors.New("elegí una opción o escribí otra")
	case q.Kind == KindSingle && n > 1:
		return "", errors.New("esta pregunta admite una sola opción")
	}
	var sb strings.Builder
	if q.Kind == KindSingle {
		if len(sel) == 1 {
			fmt.Fprintf(&sb, "Respuesta: %s", q.Options[sel[0]])
			if sel[0] == q.Recommended {
				sb.WriteString(" (la recomendada)")
			}
		} else {
			fmt.Fprintf(&sb, "Respuesta (otra, no de las opciones): %s", r.Other)
		}
	} else {
		sb.WriteString("Respuestas:")
		for _, i := range sel {
			fmt.Fprintf(&sb, "\n- %s", q.Options[i])
		}
		if r.Other != "" {
			fmt.Fprintf(&sb, "\n- Otra: %s", r.Other)
		}
	}
	var noted []int
	for i, note := range r.Notes {
		if strings.TrimSpace(note) != "" && i >= 0 && i < len(q.Options) {
			noted = append(noted, i)
		}
	}
	sort.Ints(noted)
	for _, i := range noted {
		fmt.Fprintf(&sb, "\nNota sobre %q: %s", q.Options[i], strings.TrimSpace(r.Notes[i]))
	}
	if r.Text != "" {
		fmt.Fprintf(&sb, "\nComentario: %s", r.Text)
	}
	return sb.String(), nil
}

// ParseReply reads a plain-text answer (bc answer, Telegram): for choice
// questions, "2" or "1,3" pick options (1-based); anything else is "other".
func (q Question) ParseReply(text string) Reply {
	text = strings.TrimSpace(text)
	if q.kind() == KindInput {
		return Reply{Text: text}
	}
	var sel []int
	for _, f := range strings.FieldsFunc(text, func(r rune) bool { return r == ',' || r == ' ' }) {
		n, err := strconv.Atoi(f)
		if err != nil || n < 1 || n > len(q.Options) {
			return Reply{Other: text}
		}
		sel = append(sel, n-1)
	}
	if len(sel) == 0 {
		return Reply{Other: text}
	}
	return Reply{Selected: sel}
}

// Summary is the question as plain text for chat notices: the options
// numbered (recommended marked) and how to answer with `answerHint` (e.g.
// "/answer q3" or "bc answer q3").
func (q Question) Summary(answerHint string) string {
	var sb strings.Builder
	sb.WriteString("❓ " + q.Text)
	for i, o := range q.Options {
		fmt.Fprintf(&sb, "\n%d. %s", i+1, o)
		if i == q.Recommended {
			sb.WriteString(" (recomendada)")
		}
	}
	switch q.kind() {
	case KindSingle:
		fmt.Fprintf(&sb, "\n\nRespondé con: %s <número u otra respuesta>", answerHint)
	case KindMulti:
		fmt.Fprintf(&sb, "\n\nRespondé con: %s <números separados por coma, u otra respuesta>", answerHint)
	default:
		fmt.Fprintf(&sb, "\n\nRespondé con: %s <respuesta>", answerHint)
	}
	return sb.String()
}

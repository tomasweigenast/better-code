package configui

import (
	"fmt"
	"io"
	"os"
	"strings"

	"golang.org/x/term"

	"github.com/tomasweigenast/better-code/internal/globalcfg"
	"github.com/tomasweigenast/better-code/internal/workflow"
)

// Interactive reports whether stdin and stdout are terminals.
func Interactive() bool {
	return term.IsTerminal(int(os.Stdin.Fd())) && term.IsTerminal(int(os.Stdout.Fd()))
}

// Run shows the wizard on in/out (in must be a terminal) and returns the new
// config. saved is false if the user cancelled.
func Run(in *os.File, out io.Writer, cur workflow.Config) (cfg workflow.Config, saved bool, err error) {
	m := NewModel(cur)
	if saved, err = runModel(in, out, m); err != nil || !saved {
		return cur, false, err
	}
	cfg, err = m.Config()
	return cfg, err == nil, err
}

// RunGlobal shows the global settings wizard (bc setup).
func RunGlobal(in *os.File, out io.Writer, cur globalcfg.Config) (cfg globalcfg.Config, saved bool, err error) {
	m := NewGlobalModel(cur)
	if saved, err = runModel(in, out, m); err != nil || !saved {
		return cur, false, err
	}
	cfg, err = m.Config()
	return cfg, err == nil, err
}

// wizard is a pure key-driven model.
type wizard interface {
	Key(Key)
	View() string
	Done() bool
	Cancelled() bool
}

// runModel drives m on a raw terminal; saved is false if the user cancelled.
func runModel(in *os.File, out io.Writer, m wizard) (saved bool, err error) {
	fd := int(in.Fd())
	if !term.IsTerminal(fd) {
		return false, fmt.Errorf("the wizard needs a terminal")
	}
	old, err := term.MakeRaw(fd)
	if err != nil {
		return false, err
	}
	defer func() { _ = term.Restore(fd, old) }()

	lines := 0
	draw := func() {
		if lines > 0 {
			fmt.Fprintf(out, "\x1b[%dA\x1b[J", lines)
		}
		v := m.View()
		lines = strings.Count(v, "\r\n")
		fmt.Fprint(out, v)
	}
	draw()
	buf := make([]byte, 64)
	for !m.Done() {
		n, err := in.Read(buf)
		if err != nil {
			return false, err
		}
		for _, k := range ParseKeys(buf[:n]) {
			m.Key(k)
			if m.Done() {
				break
			}
		}
		draw()
	}
	if m.Cancelled() {
		fmt.Fprint(out, "cancelado, sin cambios\r\n")
		return false, nil
	}
	return true, nil
}

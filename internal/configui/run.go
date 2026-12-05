package configui

import (
	"fmt"
	"io"
	"os"
	"strings"

	"golang.org/x/term"

	"github.com/tomasweigenast/better-code/internal/workflow"
)

// Interactive reports whether stdin and stdout are terminals.
func Interactive() bool {
	return term.IsTerminal(int(os.Stdin.Fd())) && term.IsTerminal(int(os.Stdout.Fd()))
}

// Run shows the wizard on in/out (in must be a terminal) and returns the new
// config. saved is false if the user cancelled.
func Run(in *os.File, out io.Writer, cur workflow.Config) (cfg workflow.Config, saved bool, err error) {
	fd := int(in.Fd())
	if !term.IsTerminal(fd) {
		return cur, false, fmt.Errorf("the wizard needs a terminal")
	}
	old, err := term.MakeRaw(fd)
	if err != nil {
		return cur, false, err
	}
	defer func() { _ = term.Restore(fd, old) }()

	m := NewModel(cur)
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
			return cur, false, err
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
		return cur, false, nil
	}
	cfg, err = m.Config()
	return cfg, err == nil, err
}

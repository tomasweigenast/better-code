package daemon

import (
	"fmt"
	"os/exec"
	"path/filepath"
	"runtime"
	"strings"

	"github.com/tomasweigenast/better-code/internal/globalcfg"
)

// EditorCommand is the command that opens dir: the configured editor, else
// VS Code if installed, else the system's default handler.
func EditorCommand(editor, dir string) []string {
	if f := strings.Fields(editor); len(f) > 0 {
		return append(f, dir)
	}
	if _, err := exec.LookPath("code"); err == nil {
		return []string{"code", dir}
	}
	if runtime.GOOS == "darwin" {
		return []string{"open", dir}
	}
	return []string{"xdg-open", dir}
}

// OpenInEditor opens a directory bc knows (a session's dir, a plan's project
// or a stage worktree) in the configured editor. Unknown paths are refused:
// the dashboard must not become a way to run the editor on anything.
func (d *Daemon) OpenInEditor(dir string) (string, error) {
	dir = filepath.Clean(dir)
	if !d.knownDir(dir) {
		return "", fmt.Errorf("%s is not a session, project or stage directory", dir)
	}
	cfg, _ := globalcfg.Load()
	argv := EditorCommand(cfg.Editor, dir)
	cmd := exec.Command(argv[0], argv[1:]...)
	if err := cmd.Start(); err != nil {
		return "", fmt.Errorf("%s: %w", argv[0], err)
	}
	go func() { _ = cmd.Wait() }()
	return "abierto con " + argv[0], nil
}

func (d *Daemon) knownDir(dir string) bool {
	for _, s := range d.Sessions() {
		if filepath.Clean(s.Dir) == dir {
			return true
		}
	}
	for _, p := range d.PlanStates() {
		if filepath.Clean(p.Project) == dir {
			return true
		}
		for _, st := range p.Stages {
			if st.Worktree != "" && filepath.Clean(st.Worktree) == dir {
				return true
			}
		}
	}
	return false
}

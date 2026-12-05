// Package skills embeds the Claude skills that bc installs.
package skills

import (
	"embed"
	"io/fs"
	"os"
	"path/filepath"
)

//go:embed bc-*/SKILL.md
var files embed.FS

// Install writes every skill under <root>/<name>/SKILL.md and returns the
// installed skill names.
func Install(root string) ([]string, error) {
	entries, err := fs.ReadDir(files, ".")
	if err != nil {
		return nil, err
	}
	var names []string
	for _, e := range entries {
		b, err := files.ReadFile(e.Name() + "/SKILL.md")
		if err != nil {
			return names, err
		}
		dir := filepath.Join(root, e.Name())
		if err := os.MkdirAll(dir, 0o755); err != nil {
			return names, err
		}
		if err := os.WriteFile(filepath.Join(dir, "SKILL.md"), b, 0o644); err != nil {
			return names, err
		}
		names = append(names, e.Name())
	}
	return names, nil
}

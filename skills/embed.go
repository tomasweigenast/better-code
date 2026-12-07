// Package skills embeds the Claude skills that bc installs.
package skills

import (
	"bytes"
	"embed"
	"fmt"
	"io/fs"
	"os"
	"path/filepath"
)

//go:embed bc-*/SKILL.md
var files embed.FS

// Names lists the embedded skills.
func Names() []string {
	entries, _ := fs.ReadDir(files, ".")
	var names []string
	for _, e := range entries {
		names = append(names, e.Name())
	}
	return names
}

func content(name string) ([]byte, error) {
	b, err := files.ReadFile(name + "/SKILL.md")
	if err != nil {
		return nil, fmt.Errorf("unknown skill %q", name)
	}
	return b, nil
}

// Install writes the given skills (all when none) under <root>/<name>/SKILL.md
// and returns the installed names.
func Install(root string, only ...string) ([]string, error) {
	if len(only) == 0 {
		only = Names()
	}
	var names []string
	for _, name := range only {
		b, err := content(name)
		if err != nil {
			return names, err
		}
		dir := filepath.Join(root, name)
		if err := os.MkdirAll(dir, 0o755); err != nil {
			return names, err
		}
		if err := os.WriteFile(filepath.Join(dir, "SKILL.md"), b, 0o644); err != nil {
			return names, err
		}
		names = append(names, name)
	}
	return names, nil
}

// Status reports, per skill, "missing", "current" or "modified" under root.
func Status(root, name string) string {
	want, err := content(name)
	if err != nil {
		return "missing"
	}
	got, err := os.ReadFile(filepath.Join(root, name, "SKILL.md"))
	switch {
	case err != nil:
		return "missing"
	case bytes.Equal(got, want):
		return "current"
	}
	return "modified"
}

// Uninstall removes the given skills (all when none) whose SKILL.md is
// unchanged. Edited skills are kept and reported in skipped.
func Uninstall(root string, only ...string) (removed, skipped []string, err error) {
	if len(only) == 0 {
		only = Names()
	}
	for _, name := range only {
		switch Status(root, name) {
		case "current":
			dir := filepath.Join(root, name)
			if err := os.Remove(filepath.Join(dir, "SKILL.md")); err != nil {
				return removed, skipped, err
			}
			_ = os.Remove(dir) // only if empty
			removed = append(removed, name)
		case "modified":
			skipped = append(skipped, name)
		}
	}
	return removed, skipped, nil
}

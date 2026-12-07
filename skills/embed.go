// Package skills embeds the Claude skills that bc installs.
package skills

import (
	"bufio"
	"bytes"
	"crypto/sha256"
	"embed"
	"encoding/hex"
	"fmt"
	"io/fs"
	"os"
	"path/filepath"
	"strings"
)

//go:embed bc-*/SKILL.md
var files embed.FS

// known.txt lists "<skill> <sha256>" for every SKILL.md version bc has ever
// shipped. An installed copy matching one of them was never edited by the
// user, so bc may replace it with the current version. Never remove lines;
// add one whenever a SKILL.md changes (TestKnownHasCurrent prints it).
//
//go:embed known.txt
var knownTxt string

func hash(b []byte) string {
	h := sha256.Sum256(b)
	return hex.EncodeToString(h[:])
}

func known(name, sum string) bool {
	sc := bufio.NewScanner(strings.NewReader(knownTxt))
	for sc.Scan() {
		if f := strings.Fields(sc.Text()); len(f) == 2 && f[0] == name && f[1] == sum {
			return true
		}
	}
	return false
}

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

// Skill statuses reported by Status.
const (
	Missing  = "missing"  // not installed
	Current  = "current"  // same as this bc version
	Outdated = "outdated" // an older bc version, never edited: safe to update
	Modified = "modified" // edited by the user
)

// Status reports whether a skill under root is Missing, Current, Outdated or
// Modified.
func Status(root, name string) string {
	want, err := content(name)
	if err != nil {
		return Missing
	}
	got, err := os.ReadFile(filepath.Join(root, name, "SKILL.md"))
	switch {
	case err != nil:
		return Missing
	case bytes.Equal(got, want):
		return Current
	case known(name, hash(got)):
		return Outdated
	}
	return Modified
}

// Update replaces every Outdated skill under root with the current version
// and, when root already has bc skills, installs the ones added since. It
// returns the names it wrote. Edited skills are left alone, and a root with
// no bc skill gets nothing.
func Update(root string) ([]string, error) {
	st := map[string]string{}
	has := false
	for _, n := range Names() {
		st[n] = Status(root, n)
		has = has || st[n] != Missing
	}
	var out []string
	for _, n := range Names() {
		if st[n] != Outdated && (st[n] != Missing || !has) {
			continue
		}
		if _, err := Install(root, n); err != nil {
			return out, err
		}
		out = append(out, n)
	}
	return out, nil
}

// Uninstall removes the given skills (all when none) that the user never
// edited. Edited skills are kept and reported in skipped.
func Uninstall(root string, only ...string) (removed, skipped []string, err error) {
	if len(only) == 0 {
		only = Names()
	}
	for _, name := range only {
		switch Status(root, name) {
		case Current, Outdated:
			dir := filepath.Join(root, name)
			if err := os.Remove(filepath.Join(dir, "SKILL.md")); err != nil {
				return removed, skipped, err
			}
			_ = os.Remove(dir) // only if empty
			removed = append(removed, name)
		case Modified:
			skipped = append(skipped, name)
		}
	}
	return removed, skipped, nil
}

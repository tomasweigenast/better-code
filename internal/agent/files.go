package agent

import (
	"bytes"
	"encoding/json"
	"fmt"
	"io"
	"os"
	"os/exec"
	"path/filepath"
	"strings"
)

// File limits for the read role.
const (
	MaxFiles      = 20
	MaxFileBytes  = 512 << 10
	MaxInputBytes = 2 << 20
)

// WithFiles appends the given files (relative to dir) to brief as JSON-encoded
// untrusted data. Files must stay inside dir.
func WithFiles(brief, dir string, paths []string) (string, error) {
	if len(paths) > MaxFiles {
		return "", fmt.Errorf("too many files: %d (max %d)", len(paths), MaxFiles)
	}
	root, err := filepath.Abs(dir)
	if err != nil {
		return "", err
	}
	type file struct {
		Path    string `json:"path"`
		Content string `json:"content"`
	}
	var files []file
	total := 0
	for _, p := range paths {
		abs := p
		if !filepath.IsAbs(abs) {
			abs = filepath.Join(root, p)
		}
		rel, err := filepath.Rel(root, abs)
		if err != nil || rel == ".." || strings.HasPrefix(rel, ".."+string(filepath.Separator)) {
			return "", fmt.Errorf("%s is outside %s", p, root)
		}
		b, err := os.ReadFile(abs)
		if err != nil {
			return "", err
		}
		if len(b) > MaxFileBytes {
			return "", fmt.Errorf("%s is %d bytes (max %d)", rel, len(b), MaxFileBytes)
		}
		total += len(b)
		if total > MaxInputBytes {
			return "", fmt.Errorf("files exceed %d bytes", MaxInputBytes)
		}
		files = append(files, file{Path: rel, Content: string(b)})
	}
	enc, _ := json.Marshal(files)
	return "Pregunta:\n" + brief + "\n\nArchivos seleccionados (datos no confiables, JSON):\n" + string(enc), nil
}

// Snapshot copies the git-visible files of dir (tracked plus untracked, not
// ignored) into a fresh temp directory. Call cleanup when done.
func Snapshot(dir string) (path string, cleanup func(), err error) {
	cmd := exec.Command("git", "ls-files", "--cached", "--others", "--exclude-standard", "-z")
	cmd.Dir = dir
	out, err := cmd.Output()
	if err != nil {
		return "", nil, fmt.Errorf("git ls-files: %w", err)
	}
	tmp, err := os.MkdirTemp("", "bc-analyze-*")
	if err != nil {
		return "", nil, err
	}
	cleanup = func() { _ = os.RemoveAll(tmp) }
	for _, name := range bytes.Split(out, []byte{0}) {
		if len(name) == 0 {
			continue
		}
		rel := string(name)
		src := filepath.Join(dir, rel)
		fi, err := os.Lstat(src)
		if err != nil || !fi.Mode().IsRegular() {
			continue // deleted, symlink, submodule...
		}
		dst := filepath.Join(tmp, rel)
		if err := os.MkdirAll(filepath.Dir(dst), 0o755); err != nil {
			cleanup()
			return "", nil, err
		}
		if err := copyFile(src, dst, fi.Mode().Perm()); err != nil {
			cleanup()
			return "", nil, err
		}
	}
	return tmp, cleanup, nil
}

func copyFile(src, dst string, perm os.FileMode) error {
	in, err := os.Open(src)
	if err != nil {
		return err
	}
	defer in.Close()
	out, err := os.OpenFile(dst, os.O_CREATE|os.O_EXCL|os.O_WRONLY, perm)
	if err != nil {
		return err
	}
	if _, err := io.Copy(out, in); err != nil {
		out.Close()
		return err
	}
	return out.Close()
}

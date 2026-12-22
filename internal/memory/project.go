package memory

import (
	"os"
	"os/exec"
	"path/filepath"
	"regexp"
	"strings"

	"github.com/tomasweigenast/better-code/internal/workflow"
)

// Project is the identity of the project a memory belongs to.
type Project struct {
	// Key is the stable id: the engram project name and the directory name
	// under the memory home. It is the workflow store's key, sanitized.
	Key string
	// Root is the canonical repository root (or directory).
	Root string
}

// Resolve maps any directory to its project. Every memory path uses it:
//   - a plan stage worktree belongs to the project of its plan;
//   - any other git worktree (or a subdirectory) belongs to the main
//     repository, found with --git-common-dir;
//   - anything else is its canonical path.
//
// home is BC_HOME, where the workflow stores keep their project directories.
func Resolve(home, dir string) (Project, error) {
	root, err := canonicalRoot(home, dir)
	if err != nil {
		return Project{}, err
	}
	return projectAt(root), nil
}

func projectAt(root string) Project {
	key := filepath.Base(workflow.Store{}.ProjectDir(root))
	return Project{Key: sanitizeKey(key), Root: root}
}

var unsafeKey = regexp.MustCompile(`[^a-z0-9-]+`)

func sanitizeKey(s string) string {
	s = unsafeKey.ReplaceAllString(strings.ToLower(s), "-")
	return strings.Trim(s, "-")
}

func canonicalRoot(home, dir string) (string, error) {
	abs, err := filepath.Abs(dir)
	if err != nil {
		return "", err
	}
	if r, err := filepath.EvalSymlinks(abs); err == nil {
		abs = r
	}
	if root, ok := planProjectRoot(home, abs); ok {
		return root, nil
	}
	if common, ok := gitCommonDir(abs); ok {
		if filepath.Base(common) == ".git" {
			return filepath.Dir(common), nil
		}
		return common, nil
	}
	return abs, nil
}

// planProjectRoot: a worktree of a plan stage lives under
// <home>/projects/<project>/worktrees/..., and that project's dir file names
// the repository it belongs to.
func planProjectRoot(home, dir string) (string, bool) {
	base := filepath.Join(home, "projects")
	if r, err := filepath.EvalSymlinks(base); err == nil {
		base = r
	}
	rel, err := filepath.Rel(base, dir)
	if err != nil || rel == ".." || strings.HasPrefix(rel, ".."+string(filepath.Separator)) {
		return "", false
	}
	parts := strings.Split(rel, string(filepath.Separator))
	if len(parts) < 3 || parts[1] != "worktrees" {
		return "", false
	}
	b, err := os.ReadFile(filepath.Join(base, parts[0], "dir"))
	if err != nil {
		return "", false
	}
	root := strings.TrimSpace(string(b))
	if root == "" {
		return "", false
	}
	if r, err := filepath.EvalSymlinks(root); err == nil {
		root = r
	}
	return root, true
}

// gitCommonDir is the absolute common git dir of dir ("" outside git).
func gitCommonDir(dir string) (string, bool) {
	if fi, err := os.Stat(dir); err != nil || !fi.IsDir() {
		return "", false
	}
	cmd := exec.Command("git", "-C", dir, "rev-parse", "--path-format=absolute", "--git-common-dir")
	out, err := cmd.Output()
	if err != nil {
		return "", false
	}
	p := strings.TrimSpace(string(out))
	if p == "" {
		return "", false
	}
	if r, err := filepath.EvalSymlinks(p); err == nil {
		p = r
	}
	return p, true
}

// Dir is the memory directory of a project under home: proposals, sidecar
// and the read-only snapshot.
func (p Project) Dir(home string) string {
	return filepath.Join(home, "memory", p.Key)
}

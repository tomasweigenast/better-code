package plan

import (
	"bytes"
	"fmt"
	"os"
	"os/exec"
	"path/filepath"
	"strings"
)

func git(dir string, args ...string) (string, error) {
	cmd := exec.Command("git", args...)
	cmd.Dir = dir
	var out, errb bytes.Buffer
	cmd.Stdout, cmd.Stderr = &out, &errb
	if err := cmd.Run(); err != nil {
		return out.String(), fmt.Errorf("git %s: %w: %s", strings.Join(args, " "), err, strings.TrimSpace(errb.String()+" "+out.String()))
	}
	return strings.TrimSpace(out.String()), nil
}

// RevParse resolves ref to a commit in dir.
func RevParse(dir, ref string) (string, error) {
	if ref == "" {
		ref = "HEAD"
	}
	return git(dir, "rev-parse", "--verify", ref+"^{commit}")
}

func branchExists(dir, branch string) bool {
	_, err := git(dir, "rev-parse", "--verify", "--quiet", "refs/heads/"+branch)
	return err == nil
}

// AddWorktree creates (or reuses) the worktree at path on branch, starting
// from base when the branch does not exist yet.
func AddWorktree(project, path, branch, base string) error {
	if _, err := os.Stat(path); err == nil {
		cur, err := git(path, "rev-parse", "--abbrev-ref", "HEAD")
		if err == nil && cur == branch {
			return nil
		}
		return fmt.Errorf("%s exists and is not on %s", path, branch)
	}
	if branchExists(project, branch) {
		_, err := git(project, "worktree", "add", path, branch)
		return err
	}
	_, err := git(project, "worktree", "add", "-b", branch, path, base)
	return err
}

// MergeKeep merges branch into the worktree at dir. On conflict the merge is
// left in progress and the conflicted files are returned; other failures
// abort the merge.
func MergeKeep(dir, branch string) ([]string, error) {
	_, err := git(dir, "merge", "--no-edit", "--no-ff", branch)
	if err == nil {
		return nil, nil
	}
	files := Unmerged(dir)
	if len(files) == 0 {
		_, _ = git(dir, "merge", "--abort")
		return nil, fmt.Errorf("merge %s: %w", branch, err)
	}
	return files, nil
}

// Unmerged lists the files with unresolved conflicts in the index.
func Unmerged(dir string) []string {
	out, err := git(dir, "diff", "--name-only", "--diff-filter=U")
	if err != nil || out == "" {
		return nil
	}
	return strings.Split(out, "\n")
}

// MergeInProgress reports whether dir has an unfinished merge.
func MergeInProgress(dir string) bool {
	_, err := git(dir, "rev-parse", "-q", "--verify", "MERGE_HEAD")
	return err == nil
}

// AbortMerge aborts an unfinished merge (no-op without one).
func AbortMerge(dir string) {
	if MergeInProgress(dir) {
		_, _ = git(dir, "merge", "--abort")
	}
}

// WithMarkers returns the files (relative to dir) that still contain conflict
// markers.
func WithMarkers(dir string, files []string) []string {
	var out []string
	for _, f := range files {
		b, err := os.ReadFile(filepath.Join(dir, f))
		if err != nil {
			continue // deleted: no markers
		}
		for _, line := range strings.Split(string(b), "\n") {
			if strings.HasPrefix(line, "<<<<<<< ") || strings.HasPrefix(line, ">>>>>>> ") || line == "<<<<<<<" || line == ">>>>>>>" {
				out = append(out, f)
				break
			}
		}
	}
	return out
}

// CommitMerge stages everything and concludes the merge in progress.
func CommitMerge(dir string) error {
	if _, err := git(dir, "add", "-A"); err != nil {
		return err
	}
	if left := Unmerged(dir); len(left) > 0 {
		return fmt.Errorf("unresolved conflicts in %s", strings.Join(left, ", "))
	}
	_, err := git(dir, "commit", "-q", "--no-edit")
	return err
}

// Dirty reports whether dir has uncommitted changes (untracked included).
func Dirty(dir string) bool {
	out, err := git(dir, "status", "--porcelain")
	return err == nil && out != ""
}

// CommitFiles commits files (every change when empty) with msg; it reports
// false when there was nothing to commit.
func CommitFiles(dir, msg string, files []string) (bool, error) {
	if len(files) == 0 {
		return CommitAll(dir, msg)
	}
	for _, f := range files {
		// A listed file the stage did not touch (or that does not exist) is
		// not an error: commit what is there.
		if _, err := git(dir, "add", "-A", "--", f); err != nil && !strings.Contains(err.Error(), "did not match") {
			return false, err
		}
	}
	if _, err := git(dir, "diff", "--cached", "--quiet"); err == nil {
		return false, nil
	}
	_, err := git(dir, "commit", "-q", "-m", msg)
	return err == nil, err
}

// Commits lists the commits of branch that are not in any of excl
// ("short-sha subject", oldest first).
func Commits(dir, branch string, excl ...string) []string {
	args := []string{"log", "--reverse", "--format=%h %s", branch}
	for _, x := range excl {
		args = append(args, "^"+x)
	}
	out, err := git(dir, args...)
	if err != nil || out == "" {
		return nil
	}
	return strings.Split(out, "\n")
}

// CurrentBranch is the branch checked out in dir ("" when detached).
func CurrentBranch(dir string) string {
	out, err := git(dir, "symbolic-ref", "--quiet", "--short", "HEAD")
	if err != nil {
		return ""
	}
	return out
}

// IsAncestor reports whether a is an ancestor of b.
func IsAncestor(dir, a, b string) bool {
	_, err := git(dir, "merge-base", "--is-ancestor", a, b)
	return err == nil
}

// CommitAll commits every change in dir; it reports false when there was
// nothing to commit.
func CommitAll(dir, msg string) (bool, error) {
	if _, err := git(dir, "add", "-A"); err != nil {
		return false, err
	}
	// exit 0 means no staged changes; any failure falls through to commit,
	// which reports real errors.
	if _, err := git(dir, "diff", "--cached", "--quiet"); err == nil {
		return false, nil
	}
	_, err := git(dir, "commit", "-q", "-m", msg)
	return err == nil, err
}

// RemoveWorktree deletes a worktree (keeping its branch).
func RemoveWorktree(project, path string) error {
	if _, err := os.Stat(path); os.IsNotExist(err) {
		_, _ = git(project, "worktree", "prune")
		return nil
	}
	_, err := git(project, "worktree", "remove", "--force", path)
	return err
}

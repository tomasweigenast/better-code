package plan

import (
	"bytes"
	"fmt"
	"os"
	"os/exec"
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

// MergeBranch merges branch into the worktree at dir; on conflict the merge is
// aborted and an error returned.
func MergeBranch(dir, branch string) error {
	if _, err := git(dir, "merge", "--no-edit", "--no-ff", branch); err != nil {
		_, _ = git(dir, "merge", "--abort")
		return fmt.Errorf("conflicto al mergear %s: %w", branch, err)
	}
	return nil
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

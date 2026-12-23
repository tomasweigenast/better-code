//! Which files Claude Code is about to change, and which ones it cannot.

use std::path::{Component, Path, PathBuf};

use serde_json::Value;

/// The file that a tool is about to change, absolute and without `.` or `..`.
/// None for other tools.
pub fn target(tool: &str, input: &Value, cwd: &Path) -> Option<PathBuf> {
    let key = match tool {
        "Edit" | "Write" | "MultiEdit" => "file_path",
        "NotebookEdit" => "notebook_path",
        _ => return None,
    };
    let file = input[key].as_str().filter(|file| !file.is_empty())?;
    let mut clean = PathBuf::new();
    for part in cwd.join(file).components() {
        match part {
            Component::CurDir => {}
            Component::ParentDir => {
                clean.pop();
            }
            _ => clean.push(part),
        }
    }
    Some(clean)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verdict {
    Allowed,
    /// Only better-code writes it: its home, and the plans anywhere, since they
    /// would end up in the user's repositories.
    Ours,
    /// Outside what a stage can change.
    Outside,
}

/// Whether a file can be changed. `allowed` are the directories of a stage;
/// without them, only what is ours is refused. All the paths are canonical.
pub fn verdict(file: &Path, home: &Path, allowed: Option<&[PathBuf]>) -> Verdict {
    if is_plan(file) {
        return Verdict::Ours;
    }
    let mut around = allowed.unwrap_or_default().iter().filter(|directory| file.starts_with(directory));
    if file.starts_with(home) {
        // The worktrees of the stages are there; a project that has our home
        // inside does not open it.
        let worktree = around.any(|directory| directory != home && directory.starts_with(home));
        return if worktree { Verdict::Allowed } else { Verdict::Ours };
    }
    if allowed.is_none() || around.next().is_some() { Verdict::Allowed } else { Verdict::Outside }
}

fn is_plan(file: &Path) -> bool {
    let is = |part: Option<&std::ffi::OsStr>, name| part.is_some_and(|part| part.eq_ignore_ascii_case(name));
    let mut directories = file.ancestors().skip(1);
    is(file.file_name(), "plan.yml")
        || is(file.file_name(), "plan.yaml")
        || directories.any(|directory| is(directory.file_name(), ".plan"))
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    const HOME: &str = "/h/.better-code";

    fn judge(file: &str, allowed: Option<&[&str]>) -> Verdict {
        let file = target("Write", &json!({"file_path": file}), Path::new("/repo")).unwrap();
        let allowed = allowed.map(|allowed| allowed.iter().map(PathBuf::from).collect::<Vec<_>>());
        verdict(&file, Path::new(HOME), allowed.as_deref())
    }

    /// TestWriteGuard of the Go version. The files of `.plan/` are refused now,
    /// and a worktree is only open to who works in it.
    #[test]
    fn plans_and_our_home_are_not_written() {
        let worktree = "/h/.better-code/projects/x/worktrees/m11/M11.2";
        for file in [
            "/h/.better-code/projects/x/plans/m1/src/plan.yml",
            "/repo/.plan/m10/plan.yml",
            "plan.yaml",
            "/repo/.plan/m10/M10.2-report.md",
            ".plan/QUESTIONS.md",
            "/h/.better-code/projects/x/worktrees/m11/M11.2/plan.yml",
            "/h/.better-code/projects/x/worktrees/m11",
            "/repo/../h/.better-code/config",
            "/repo/PLAN.YML",
        ] {
            for allowed in [None, Some(&[worktree, "/repo"][..])] {
                assert_eq!(judge(file, allowed), Verdict::Ours, "{file}");
            }
        }
        for file in ["/repo/main.go", "/h/.better-codex/a", "/repo/plan/a.md", "/repo/.plan", "my-plan.yml"] {
            assert_eq!(judge(file, None), Verdict::Allowed, "{file}");
        }
        let image = format!("{worktree}/internal/css/image.go");
        assert_eq!(judge(&image, Some(&[worktree])), Verdict::Allowed);
        assert_eq!(judge(&image, None), Verdict::Ours);
    }

    #[test]
    fn a_stage_only_changes_its_directories() {
        let allowed = Some(&["/w/a", "/h"][..]);
        assert_eq!(judge("/w/a/b/../c.rs", allowed), Verdict::Allowed);
        for outside in ["/w/a/../b/c.rs", "/w/ab/c.rs", "main.rs", "/etc/hosts"] {
            assert_eq!(judge(outside, allowed), Verdict::Outside, "{outside}");
        }
        assert_eq!(judge("/h/.better-code/db", allowed), Verdict::Ours, "although it is inside of /h");
        assert_eq!(judge("/w/a/x", Some(&[])), Verdict::Outside);
    }

    #[test]
    fn only_some_tools_change_files() {
        let target = |tool, input| target(tool, &input, Path::new("/repo"));
        for tool in ["Edit", "Write", "MultiEdit"] {
            assert_eq!(target(tool, json!({"file_path": "./a/../b.rs"})), Some("/repo/b.rs".into()));
        }
        assert_eq!(target("NotebookEdit", json!({"notebook_path": "/x/a.ipynb"})), Some("/x/a.ipynb".into()));
        assert_eq!(target("Write", json!({"file_path": "../../../a"})), Some("/a".into()));
        assert_eq!(target("Read", json!({"file_path": "a"})), None);
        assert_eq!(target("Write", json!({"file_path": ""})), None);
        assert_eq!(target("Write", json!({})), None);
    }
}

//! What an ACP agent may do without asking the user.

use std::fs;
use std::io::ErrorKind;
use std::path::Path;

use serde_json::Value;

use crate::spec::AcpPolicy;
use crate::transcript::text;

/// A tool call as the agent describes it.
#[derive(Clone, Copy)]
pub(crate) struct ToolCall<'a>(pub &'a Value);

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Decision {
    Allow,
    Deny,
    Ask,
}

/// What does not depend on the call.
pub(crate) struct Rules<'a> {
    pub policy: AcpPolicy,
    pub role: &'a str,
    /// Where the agent works.
    pub root: &'a Path,
    pub commands: &'a [String],
}

impl<'a> ToolCall<'a> {
    pub fn kind(self) -> &'a str {
        text(self.0, "/kind")
    }

    pub fn command(self) -> &'a str {
        text(self.0, "/rawInput/command")
    }

    fn cwd(self) -> &'a str {
        text(self.0, "/rawInput/cwd")
    }

    pub fn file(self) -> &'a str {
        match text(self.0, "/rawInput/file_path") {
            "" => text(self.0, "/rawInput/path"),
            file => file,
        }
    }

    /// For the user, who decides by it.
    pub fn describe(self) -> String {
        if !self.command().is_empty() {
            format!("{} (cwd {})", self.command(), self.cwd())
        } else if !self.file().is_empty() {
            format!("{} {}", self.kind(), self.file())
        } else {
            text(self.0, "/title").into()
        }
    }
}

impl Rules<'_> {
    pub fn decide(&self, call: ToolCall) -> Decision {
        match self.policy {
            AcpPolicy::Manual => Decision::Ask,
            _ if self.allows(call) => Decision::Allow,
            AcpPolicy::Auto => Decision::Ask,
            AcpPolicy::Strict => Decision::Deny,
        }
    }

    fn allows(&self, call: ToolCall) -> bool {
        if self.role != "tests" {
            return false;
        }
        match call.kind() {
            "execute" => {
                // A command in the background could do anything later.
                let background = !matches!(
                    call.0.pointer("/rawInput/run_in_background"),
                    None | Some(Value::Null | Value::Bool(false))
                );
                let cwd = Path::new(call.cwd());
                !background
                    && cwd.is_absolute()
                    && is_clean(call.cwd())
                    && fs::canonicalize(cwd)
                        .is_ok_and(|cwd| fs::canonicalize(self.root).is_ok_and(|root| cwd == root))
                    && self.commands.iter().any(|command| command == call.command())
            }
            "edit" => {
                // With two paths, we cannot know which one it will use.
                let other = text(call.0, "/rawInput/path");
                (other.is_empty() || other == call.file()) && is_test_within(self.root, call.file())
            }
            _ => false,
        }
    }
}

/// Without `.`, `..` or empty parts: it says what it is.
fn is_clean(path: &str) -> bool {
    let relative = path.strip_prefix('/').unwrap_or(path);
    path == "/" || relative.split('/').all(|part| !matches!(part, "" | "." | ".."))
}

/// Whether a file is only of tests, by its name and in the languages where that
/// is the custom.
fn is_test_name(path: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or(path);
    let Some((stem, extension)) = name.rsplit_once('.') else { return false };
    let ends = |endings: &[&str]| endings.iter().any(|ending| stem.ends_with(ending));
    match extension {
        "go" | "rs" | "dart" => ends(&["_test"]),
        "py" => ends(&["_test"]) || stem.starts_with("test_"),
        "rb" => ends(&["_test", "_spec"]),
        "ts" | "tsx" | "js" | "jsx" | "mjs" | "cjs" => ends(&[".test", ".spec"]),
        "java" | "kt" | "cs" | "php" | "swift" => ends(&["Test", "Tests"]),
        _ => false,
    }
}

/// Whether `path` is a test file, that exists or can be created, and that is
/// really inside `root` after following links.
fn is_test_within(root: &Path, path: &str) -> bool {
    if !is_test_name(path) || !is_clean(path) {
        return false;
    }
    let Ok(real_root) = fs::canonicalize(root) else { return false };
    let path = root.join(path);
    // For a new file, the closest directory that exists decides.
    for (depth, path) in path.ancestors().enumerate() {
        match fs::canonicalize(path) {
            Ok(real) if !real.starts_with(&real_root) => return false,
            Ok(real) if depth > 0 => return real.is_dir(),
            Ok(real) => return real.is_file() && real.to_str().is_some_and(is_test_name),
            // Neither what we cannot read nor a broken link, which would be
            // created wherever it points to.
            Err(e) if e.kind() != ErrorKind::NotFound => return false,
            Err(_) => match fs::symlink_metadata(path) {
                Err(e) if e.kind() == ErrorKind::NotFound => {}
                _ => return false,
            },
        }
    }
    false
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use serde_json::json;
    use std::os::unix::fs::symlink;
    use std::path::PathBuf;
    use tempfile::TempDir;

    struct Case {
        dir: TempDir,
        root: PathBuf,
    }

    /// `root` is a worktree next to `outside`, with links between them.
    fn case() -> Case {
        let dir = tempfile::tempdir_in(std::env::temp_dir().canonicalize().unwrap()).unwrap();
        let root = dir.path().join("root");
        let outside = dir.path().join("outside");
        for path in [&root.join("pkg"), &outside] {
            fs::create_dir_all(path).unwrap();
        }
        for file in ["app.go", "real_test.go", "pkg/a_test.go"] {
            fs::write(root.join(file), "").unwrap();
        }
        fs::write(outside.join("their_test.go"), "").unwrap();
        fs::create_dir(root.join("dir_test.go")).unwrap();
        symlink(&outside, root.join("escape")).unwrap();
        symlink("app.go", root.join("app_test.go")).unwrap();
        symlink(outside.join("their_test.go"), root.join("their_test.go")).unwrap();
        symlink(outside.join("new_test.go"), root.join("broken_test.go")).unwrap();
        symlink("missing", root.join("broken_dir")).unwrap();
        symlink("pkg", root.join("inner")).unwrap();
        symlink(&root, dir.path().join("link")).unwrap();
        Case { dir, root }
    }

    fn decide(case: &Case, policy: AcpPolicy, call: Value) -> Decision {
        let commands = ["go test ./...".to_owned()];
        Rules { policy, role: "tests", root: &case.root, commands: &commands }.decide(ToolCall(&call))
    }

    fn edit(path: impl AsRef<Path>) -> Value {
        json!({"kind": "edit", "rawInput": {"file_path": path.as_ref()}})
    }

    #[test]
    fn policies() {
        let case = case();
        let test = || edit("new_test.go");
        assert_eq!(decide(&case, AcpPolicy::Auto, test()), Decision::Allow);
        assert_eq!(decide(&case, AcpPolicy::Strict, test()), Decision::Allow);
        assert_eq!(decide(&case, AcpPolicy::Manual, test()), Decision::Ask);
        assert_eq!(decide(&case, AcpPolicy::Auto, edit("app.go")), Decision::Ask);
        assert_eq!(decide(&case, AcpPolicy::Strict, edit("app.go")), Decision::Deny);
        let rules = Rules { policy: AcpPolicy::Auto, role: "implement", root: &case.root, commands: &[] };
        assert_eq!(rules.decide(ToolCall(&test())), Decision::Ask, "only for the tests role");
    }

    #[test]
    fn edits_of_tests_inside_the_worktree() {
        let case = case();
        for path in [
            "new_test.go",
            "real_test.go",
            "pkg/a_test.go",
            "new/deep/a_test.go",
            // A link that stays inside.
            "inner/a_test.go",
            "inner/new_test.go",
        ] {
            assert_eq!(decide(&case, AcpPolicy::Strict, edit(path)), Decision::Allow, "{path}");
            let absolute = case.root.join(path);
            assert_eq!(decide(&case, AcpPolicy::Strict, edit(absolute)), Decision::Allow, "/{path}");
        }
        // The worktree itself may be reached through a link.
        let through = case.dir.path().join("link/new_test.go");
        assert_eq!(decide(&case, AcpPolicy::Strict, edit(through)), Decision::Allow);
        let by_path = json!({"kind": "edit", "rawInput": {"path": "new_test.go"}});
        assert_eq!(decide(&case, AcpPolicy::Strict, by_path), Decision::Allow);
    }

    #[test]
    fn tests_are_known_by_their_name_in_every_language() {
        for path in [
            "a_test.go",
            "a_test.py",
            "a_test.rs",
            "a_test.rb",
            "a_test.dart",
            "test_a.py",
            "a_spec.rb",
            "a.test.ts",
            "a.test.tsx",
            "a.spec.js",
            "a.spec.jsx",
            "a.test.mjs",
            "a.spec.cjs",
            "ATest.java",
            "ATests.kt",
            "ATests.cs",
            "ATest.php",
            "src/deep/ATests.swift",
        ] {
            assert!(is_test_name(path), "{path}");
        }
        for path in [
            "",
            "a_test",
            "a.go",
            "test_a.go",
            "a_spec.py",
            "a_test.ts",
            "test.ts",
            "a.test.py",
            "a.test.ts.sh",
            "latest.php",
            "contest.java",
            "Test/a.java",
            "a_test.go/b.go",
            "test_a.py/run.py",
            "conftest.py",
        ] {
            assert!(!is_test_name(path), "{path}");
        }
        let case = case();
        assert_eq!(decide(&case, AcpPolicy::Strict, edit("web/a.test.ts")), Decision::Allow);
        assert_eq!(decide(&case, AcpPolicy::Strict, edit("escape/a.test.ts")), Decision::Deny);
        assert_eq!(decide(&case, AcpPolicy::Strict, edit("../outside/test_a.py")), Decision::Deny);
        // By its real name too.
        symlink("app.go", case.root.join("app.test.ts")).unwrap();
        assert_eq!(decide(&case, AcpPolicy::Strict, edit("app.test.ts")), Decision::Deny);
    }

    #[test]
    fn edits_that_are_not_approved() {
        let case = case();
        for path in [
            "",
            "app.go",
            "a_test.go.sh",
            "dir_test.go",
            // Dots, even if they end up inside.
            "../outside/x_test.go",
            "../root/x_test.go",
            "pkg/../x_test.go",
            "pkg/../../outside/x_test.go",
            "./x_test.go",
            "pkg//x_test.go",
            "escape/../../outside/x_test.go",
            // Links that lead outside, or to something else.
            "escape/new_test.go",
            "escape/their_test.go",
            "escape/new/deep_test.go",
            "their_test.go",
            "app_test.go",
            "broken_test.go",
            "broken_dir/x_test.go",
            // Below a file.
            "app.go/x_test.go",
        ] {
            assert_eq!(decide(&case, AcpPolicy::Strict, edit(path)), Decision::Deny, "{path}");
            if !path.is_empty() {
                let absolute = format!("{}/{path}", case.root.display());
                assert_eq!(decide(&case, AcpPolicy::Strict, edit(&absolute)), Decision::Deny, "{absolute}");
            }
        }
        for path in ["outside/x_test.go", "outside/their_test.go", "root2/x_test.go", "x_test.go"] {
            let path = case.dir.path().join(path);
            assert_eq!(decide(&case, AcpPolicy::Strict, edit(&path)), Decision::Deny, "{path:?}");
        }
        for call in [
            json!({"kind": "delete", "rawInput": {"file_path": "new_test.go"}}),
            json!({"rawInput": {"file_path": "new_test.go"}}),
            json!({"kind": "edit", "rawInput": {"file_path": "new_test.go", "path": "app.go"}}),
            json!({"kind": "edit", "rawInput": {"file_path": ["new_test.go"]}}),
            json!({"kind": "edit"}),
            Value::Null,
        ] {
            assert_eq!(decide(&case, AcpPolicy::Strict, call.clone()), Decision::Deny, "{call}");
        }
    }

    #[test]
    fn only_the_exact_command_from_the_root() {
        let case = case();
        let run = |command: &str, cwd: &str, background: Value| {
            let input = json!({"command": command, "cwd": cwd, "run_in_background": background});
            decide(&case, AcpPolicy::Strict, json!({"kind": "execute", "rawInput": input}))
        };
        let root = case.root.to_str().unwrap();
        let link = case.dir.path().join("link");
        let ok = "go test ./...";
        assert_eq!(run(ok, root, Value::Null), Decision::Allow);
        assert_eq!(run(ok, root, false.into()), Decision::Allow);
        assert_eq!(run(ok, link.to_str().unwrap(), Value::Null), Decision::Allow);
        for command in ["", "go test ./... ", "go test ./...; rm -rf /", "go test", "cd / && go test ./..."] {
            assert_eq!(run(command, root, Value::Null), Decision::Deny, "{command}");
        }
        for background in [Value::Bool(true), "false".into(), 0.into()] {
            assert_eq!(run(ok, root, background.clone()), Decision::Deny, "{background}");
        }
        for cwd in [
            "",
            ".",
            "/",
            &format!("{root}/"),
            &format!("{root}/pkg"),
            &format!("{root}/pkg/.."),
            &format!("{root}/escape"),
            &format!("{root}/missing"),
            case.dir.path().to_str().unwrap(),
        ] {
            assert_eq!(run(ok, cwd, Value::Null), Decision::Deny, "{cwd}");
        }
    }

    #[test]
    fn descriptions() {
        let describe = |call: Value| ToolCall(&call).describe();
        let command = json!({"kind": "execute", "title": "t", "rawInput": {"command": "ls", "cwd": "/a"}});
        assert_eq!(describe(command), "ls (cwd /a)");
        assert_eq!(describe(edit("a.go")), "edit a.go");
        assert_eq!(describe(json!({"title": "Think"})), "Think");
    }
}

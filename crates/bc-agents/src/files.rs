//! What agents that only read work on.

use std::fs;
use std::io::Read;
use std::path::{Component, Path};
use std::process::Command;

use anyhow::{Context, Result, bail, ensure};
use serde_json::json;
use tempfile::TempDir;

use crate::Prompts;

const FILES_MAX: usize = 20;
const FILE_MAX: u64 = 512 << 10;
const TOTAL_MAX: usize = 2 << 20;

/// A brief with a question about some files of `dir` and their contents.
pub fn with_files(
    prompts: &Prompts,
    question: &str,
    dir: &Path,
    paths: &[impl AsRef<Path>],
) -> Result<String> {
    ensure!(paths.len() <= FILES_MAX, "too many files: {} (at most {FILES_MAX})", paths.len());
    let root = fs::canonicalize(dir).with_context(|| format!("opening {}", dir.display()))?;
    let mut files = Vec::new();
    let mut total = 0;
    for path in paths {
        let path = path.as_ref();
        let name = path.display();
        // Links count as what they point to.
        let real = fs::canonicalize(root.join(path)).with_context(|| format!("opening {name}"))?;
        let Ok(relative) = real.strip_prefix(&root) else { bail!("{name} is outside {}", root.display()) };
        ensure!(real.is_file(), "{name} is not a file");
        let mut content = Vec::new();
        fs::File::open(&real)
            .and_then(|file| file.take(FILE_MAX + 1).read_to_end(&mut content))
            .with_context(|| format!("reading {name}"))?;
        ensure!(content.len() as u64 <= FILE_MAX, "{name} is larger than {} KB", FILE_MAX >> 10);
        total += content.len();
        ensure!(total <= TOTAL_MAX, "the files are larger than {} MB together", TOTAL_MAX >> 20);
        files.push(json!({"path": relative.to_string_lossy(), "content": String::from_utf8_lossy(&content)}));
    }
    let files = serde_json::to_string(&files)?;
    prompts.render("agent.files", &[("question", question), ("files", &files)])
}

/// A copy of the files of `dir` that git does not ignore, committed or not.
/// It is deleted when the result is dropped.
pub fn snapshot(dir: &Path) -> Result<TempDir> {
    let mut command = Command::new("git");
    command.args(["ls-files", "--cached", "--others", "--exclude-standard", "-z"]).current_dir(dir);
    let list = command.output().context("running git")?;
    let error = String::from_utf8_lossy(&list.stderr);
    ensure!(list.status.success(), "listing the files of {}: {}", dir.display(), error.trim());
    let copy = tempfile::Builder::new().prefix("bc-analyze-").tempdir()?;
    for name in list.stdout.split(|&b| b == 0).filter(|name| !name.is_empty()) {
        let name = path(name)?;
        ensure!(
            name.components().all(|part| matches!(part, Component::Normal(_))),
            "odd path {}",
            name.display()
        );
        let from = dir.join(name);
        // Not links, submodules or what was deleted.
        if !fs::symlink_metadata(&from).is_ok_and(|file| file.is_file()) {
            continue;
        }
        let to = copy.path().join(name);
        if let Some(parent) = to.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::copy(&from, &to).with_context(|| format!("copying {}", name.display()))?;
    }
    Ok(copy)
}

#[cfg(unix)]
fn path(name: &[u8]) -> Result<&Path> {
    use std::os::unix::ffi::OsStrExt;
    Ok(Path::new(std::ffi::OsStr::from_bytes(name)))
}

#[cfg(not(unix))]
fn path(name: &[u8]) -> Result<&Path> {
    Ok(Path::new(std::str::from_utf8(name)?))
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    #[test]
    fn briefs_with_files() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("root");
        fs::create_dir(&root).unwrap();
        fs::write(root.join("a.go"), "package a").unwrap();
        fs::write(root.join("big"), vec![b'x'; FILE_MAX as usize + 1]).unwrap();
        fs::write(dir.path().join("secret"), "x").unwrap();
        symlink("../secret", root.join("link")).unwrap();
        let brief = |paths: &[&str]| with_files(&Prompts::default(), "why?", &root, paths);
        let text = brief(&["a.go"]).unwrap();
        assert!(text.starts_with("Pregunta:\nwhy?\n"));
        assert!(text.ends_with(r#"[{"content":"package a","path":"a.go"}]"#), "{text}");
        assert!(brief(&[root.join("a.go").to_str().unwrap()]).unwrap().contains(r#""path":"a.go""#));
        for (path, message) in [
            ("../secret", "is outside"),
            ("link", "is outside"),
            ("/etc/hosts", "is outside"),
            ("missing", "opening missing"),
            (".", "is not a file"),
            ("big", "larger than 512 KB"),
        ] {
            let error = format!("{:#}", brief(&[path]).unwrap_err());
            assert!(error.contains(message), "{error}");
        }
        assert!(brief(&["a.go"; 21]).is_err());
    }

    #[test]
    fn snapshots() {
        let dir = tempfile::tempdir().unwrap();
        assert!(snapshot(dir.path()).unwrap_err().to_string().contains("not a git repository"));
        assert!(Command::new("git").args(["init", "-q"]).current_dir(dir.path()).status().unwrap().success());
        let write = |name: &str| fs::write(dir.path().join(name), name).unwrap();
        fs::create_dir(dir.path().join("sub")).unwrap();
        fs::write(dir.path().join(".gitignore"), "secret\n").unwrap();
        ["a.go", "secret", "sub/ñ b.txt"].iter().for_each(|name| write(name));
        symlink("a.go", dir.path().join("link")).unwrap();
        let copy = snapshot(dir.path()).unwrap();
        assert_eq!(fs::read_to_string(copy.path().join("sub/ñ b.txt")).unwrap(), "sub/ñ b.txt");
        assert!(copy.path().join("a.go").exists());
        assert!(!copy.path().join("secret").exists() && !copy.path().join("link").exists());
        let path = copy.path().to_owned();
        drop(copy);
        assert!(!path.exists());
    }
}

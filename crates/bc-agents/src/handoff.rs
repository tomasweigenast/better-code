//! For an agent that takes over the unfinished work of another one.

use std::collections::VecDeque;
use std::path::Path;
use std::time::Duration;

use anyhow::Result;
use bc_proto::What;

use crate::Prompts;
use crate::files::git_command;
use crate::process::output;
use crate::transcript::{head, tail, tool_line};

const TEXTS: usize = 6;
const TOOLS: usize = 40;
const TEXT_MAX: usize = 1500;
const CHANGES_MAX: usize = 4000;

/// The last things that an agent said and did.
#[derive(Clone, Debug, Default)]
pub struct Recorder {
    texts: VecDeque<String>,
    tools: VecDeque<String>,
}

impl Recorder {
    pub fn record(&mut self, what: &What) {
        let (list, max, line) = match what {
            What::Text { text } => {
                let text = text.trim();
                let end = tail(text, TEXT_MAX);
                let mark = if end.len() < text.len() { "…" } else { "" };
                (&mut self.texts, TEXTS, format!("{mark}{end}"))
            }
            What::Tool { name, summary, .. } => {
                (&mut self.tools, TOOLS, tool_line(name, summary).into_owned())
            }
            _ => return,
        };
        if line.is_empty() {
            return;
        }
        if list.len() == max {
            list.pop_front();
        }
        list.push_back(line);
    }
}

pub struct Handoff<'a> {
    /// The original one.
    pub brief: &'a str,
    /// The previous agent, e.g. codex/gpt-5.
    pub from: &'a str,
    /// Why it stopped.
    pub reason: &'a str,
    pub cwd: &'a Path,
    /// The environment of the user's session, for git.
    pub env: &'a [(String, String)],
}

/// The brief for an agent that continues what another one was doing.
pub fn handoff(prompts: &Prompts, handoff: &Handoff, previous: &Recorder) -> Result<String> {
    let tools: Vec<_> = previous.tools.iter().map(|tool| format!("- {tool}")).collect();
    let messages: Vec<_> = previous.texts.iter().map(String::as_str).collect();
    prompts.render(
        "agent.handoff",
        &[
            ("brief", handoff.brief),
            ("from", handoff.from),
            ("reason", handoff.reason),
            ("changes", &working_changes(handoff.cwd, handoff.env)),
            ("tools", &tools.join("\n")),
            ("messages", &messages.join("\n\n---\n\n")),
        ],
    )
}

/// What git sees that changed in `dir`. Empty if nothing did, or if it is not
/// a repository.
pub fn working_changes(dir: &Path, env: &[(String, String)]) -> String {
    let git = |args: &[&str]| {
        let mut command = git_command(env);
        // Another agent may be using the repository.
        command.arg("--no-optional-locks").args(args).current_dir(dir);
        output(&mut command, Duration::from_secs(3)).unwrap_or_default().trim_end().to_owned()
    };
    let mut changes = git(&["status", "--short"]);
    if changes.is_empty() {
        return changes;
    }
    let stat = git(&["diff", "--stat=100", "HEAD"]);
    if !stat.is_empty() {
        changes = format!("{changes}\n\n{stat}");
    }
    if changes.len() > CHANGES_MAX { format!("{}\n[...]", head(&changes, CHANGES_MAX)) } else { changes }
}

#[cfg(test)]
mod tests {
    use std::process::Command;

    use super::*;

    fn text(text: &str) -> What {
        What::Text { text: text.into() }
    }

    fn tool(name: &str, summary: &str) -> What {
        What::Tool { id: "".into(), name: name.into(), summary: summary.into(), input: "long".into() }
    }

    #[test]
    fn tells_what_was_done() {
        let dir = tempfile::tempdir().unwrap();
        let mut recorder = Recorder::default();
        for what in
            [text(" first step\n"), text(" "), tool("Edit", "main.go"), tool("TodoWrite", ""), tool("", "")]
        {
            recorder.record(&what);
        }
        recorder.record(&What::ToolResult { id: "".into(), output: "secret".into(), error: false });
        let previous =
            Handoff { brief: "do X", from: "codex", reason: "usage limit", cwd: dir.path(), env: &[] };
        let brief = handoff(&Prompts::default(), &previous, &recorder).unwrap();
        for part in ["(codex)", "(usage limit)", "\n- Edit: main.go\n- TodoWrite\n", "\nfirst step\n", "do X"]
        {
            assert!(brief.contains(part), "no {part:?} in {brief}");
        }
        assert!(!brief.contains("secret") && !brief.contains("Current changes"));
    }

    #[test]
    fn keeps_only_the_last() {
        let mut recorder = Recorder::default();
        for i in 0..100 {
            recorder.record(&text(&format!("t{i}")));
            recorder.record(&tool("Read", &i.to_string()));
        }
        assert_eq!(recorder.texts, ["t94", "t95", "t96", "t97", "t98", "t99"]);
        assert_eq!((recorder.tools.len(), recorder.tools[0].as_str()), (40, "Read: 60"));
        recorder.record(&text(&"ñ".repeat(1000)));
        assert_eq!(recorder.texts[5], format!("…{}", "ñ".repeat(750)));
    }

    #[test]
    fn changes_of_a_repository() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(working_changes(dir.path(), &[]), "", "not a repository");
        assert_eq!(working_changes(&dir.path().join("missing"), &[]), "");
        let git = |args: &[&str]| {
            let mut command = Command::new("git");
            command.args(["-c", "user.name=a", "-c", "user.email=a@a"]).args(args).current_dir(dir.path());
            assert!(command.output().unwrap().status.success(), "{args:?}");
        };
        git(&["init", "-q"]);
        assert_eq!(working_changes(dir.path(), &[]), "");
        std::fs::write(dir.path().join("a.txt"), "one\n").unwrap();
        assert_eq!(working_changes(dir.path(), &[]), "?? a.txt", "no commits yet");
        git(&["add", "."]);
        git(&["-c", "commit.gpgsign=false", "commit", "-q", "-m", "x"]);
        std::fs::write(dir.path().join("a.txt"), "two\n").unwrap();
        let changes = working_changes(dir.path(), &[]);
        assert!(changes.starts_with(" M a.txt\n\n a.txt | 2 +-"), "{changes}");
        for i in 0..300 {
            std::fs::write(dir.path().join(format!("a-long-file-name-{i}")), "").unwrap();
        }
        let changes = working_changes(dir.path(), &[]);
        assert!(changes.ends_with("\n[...]") && changes.len() < CHANGES_MAX + 10);
    }
}

#[cfg(unix)]
#[test]
fn git_runs_with_the_path_of_the_session() {
    use std::os::unix::fs::PermissionsExt;

    let bin = tempfile::tempdir().unwrap();
    // A git that only the session's PATH has: the core's own PATH never finds it.
    let fake = bin.path().join("git");
    std::fs::write(&fake, "#!/bin/sh\ncase \"$*\" in *status*) echo \" M session.txt\";; esac\n").unwrap();
    std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let path = format!("{}:/usr/bin:/bin", bin.path().display());
    let session = [("PATH".to_owned(), path)];
    assert!(working_changes(dir.path(), &session).contains("session.txt"));
    assert_eq!(working_changes(dir.path(), &[]), "", "without the session, git is the one of this process");
}

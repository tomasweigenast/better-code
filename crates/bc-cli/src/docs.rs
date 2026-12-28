//! What the prompts and skills say to agents must exist: every skill that is
//! named, every `bcode` command and flag that is written as one, and every skill
//! directory that is delivered. Checked against the commands that clap knows.

use std::path::Path;

use clap::{Command, CommandFactory};

use crate::args::Args;

/// A word of a command line. Quoted words are values, never commands or flags.
struct Word {
    text: String,
    quoted: bool,
}

/// The words of the command that starts after `bcode `, up to where the line
/// stops (a pipe, a redirection, a closing quote of the code span...).
fn words(rest: &str) -> Vec<Word> {
    let mut out = Vec::new();
    let mut chars = rest.chars().peekable();
    while let Some(&c) = chars.peek() {
        if c == '\n' || "|;&<>()`".contains(c) {
            break;
        }
        if c.is_whitespace() {
            chars.next();
            continue;
        }
        let mut word = Word { text: String::new(), quoted: false };
        while let Some(&c) = chars.peek() {
            if c.is_whitespace() || "|;&<>()`".contains(c) {
                break;
            }
            chars.next();
            if c == '"' || c == '\'' {
                word.quoted = true;
                for inner in chars.by_ref() {
                    if inner == c {
                        break;
                    }
                    word.text.push(inner);
                }
            } else {
                word.text.push(c);
            }
        }
        out.push(word);
    }
    out
}

/// Checks the command line that starts after `bcode `. Strict: every command and
/// flag must exist. Lenient (prose): only a known first word is checked.
/// Returns how many subcommands it named, or the problem.
fn check_line(root: &Command, rest: &str, strict: bool) -> Result<usize, String> {
    let words = words(rest);
    let Some(first) = words.first() else { return Ok(0) };
    // Placeholders such as `bcode <command>` describe a shape, not a command.
    if first.text.contains(['<', '[', '{']) {
        return Ok(0);
    }
    if !strict && root.find_subcommand(&first.text).is_none() {
        return Ok(0);
    }
    let mut node = root;
    let mut path = String::from("bcode");
    let mut named = 0;
    let mut at = 0;
    while let Some(word) = words.get(at) {
        if word.quoted || word.text.starts_with('-') {
            break;
        }
        if node.get_subcommands().next().is_none() {
            break;
        }
        if let Some(sub) = node.find_subcommand(&word.text) {
            node = sub;
            path = format!("{path} {}", word.text);
            named += 1;
            at += 1;
            continue;
        }
        let takes_values = node.get_positionals().next().is_some();
        if takes_values || !strict {
            break;
        }
        return Err(format!("`{path} {}` is not a bcode command", word.text));
    }
    if !strict {
        return Ok(named);
    }
    for word in words.iter().skip(at) {
        if word.quoted {
            continue;
        }
        let Some(flag) = word.text.strip_prefix("--").or_else(|| word.text.strip_prefix('-')) else {
            continue;
        };
        if flag.is_empty() {
            continue;
        }
        let long = word.text.starts_with("--");
        let name = flag.split('=').next().unwrap_or_default();
        let known = node.get_arguments().any(|arg| {
            if long {
                arg.get_long() == Some(name)
            } else {
                name.chars().count() == 1 && arg.get_short() == name.chars().next()
            }
        });
        if !known {
            return Err(format!("`{path}` has no option `{}`", word.text));
        }
    }
    Ok(named)
}

/// The text of the skills and of the prompts, with where each comes from.
fn texts() -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = bc_agents::Prompts::list()
        .iter()
        .map(|prompt| (format!("prompt {}", prompt.key), prompt.default.to_owned()))
        .collect();
    let skills = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../skills");
    for entry in std::fs::read_dir(&skills).expect("the skills directory") {
        let path = entry.unwrap().path();
        if path.is_dir() {
            let file = path.join("SKILL.md");
            let text = std::fs::read_to_string(&file).unwrap_or_default();
            out.push((format!("skill {}", file.display()), text));
        }
    }
    out
}

/// Each `bcode` command line in a text, with whether it is code (`strict`).
/// Code is a fenced block or a code span.
fn command_lines(text: &str) -> Vec<(bool, String)> {
    let mut out = Vec::new();
    let mut fenced = false;
    for line in text.lines() {
        if line.trim_start().starts_with("```") {
            fenced = !fenced;
            continue;
        }
        if fenced {
            out.extend(occurrences(line).into_iter().map(|rest| (true, rest)));
            continue;
        }
        for (index, span) in line.split('`').enumerate() {
            let code = index % 2 == 1;
            out.extend(occurrences(span).into_iter().map(|rest| (code, rest)));
        }
    }
    out
}

/// The text after each `bcode ` that starts a word in `line`.
fn occurrences(line: &str) -> Vec<String> {
    let mut out = Vec::new();
    for (index, _) in line.match_indices("bcode ") {
        let before = line[..index].chars().next_back();
        let starts_word = before.is_none_or(|c| !(c.is_alphanumeric() || "-_./".contains(c)));
        if starts_word {
            out.push(line[index + "bcode ".len()..].to_owned());
        }
    }
    out
}

/// Every `bcode` command that the texts write must exist; code must be exact.
pub fn problems_in_commands() -> Vec<String> {
    let mut root = Args::command();
    root.build();
    let mut problems = Vec::new();
    for (name, text) in texts() {
        for (strict, rest) in command_lines(&text) {
            if let Err(problem) = check_line(&root, &rest, strict) {
                problems.push(format!(
                    "{name}: {problem} (in `bcode {}`)",
                    rest.lines().next().unwrap_or_default()
                ));
            }
        }
    }
    problems
}

/// Every skill that a text names: `better-code:<name>` or a `bc-<name>` word.
pub fn skills_named(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    for word in text.split(|c: char| !(c.is_ascii_alphanumeric() || c == '-' || c == ':' || c == '_')) {
        if let Some(name) = word.strip_prefix("better-code:").filter(|name| !name.is_empty()) {
            out.push(name.to_owned());
        } else if word.starts_with("bc-") && word.len() > 3 {
            out.push(word.to_owned());
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use bc_agents::{Prompts, Role};

    use super::*;

    /// The full name of the command that starts after `bcode `, without its values.
    /// None for a shape (`bcode <command>`) or a group that is only mentioned.
    fn command_named(root: &Command, rest: &str) -> Option<String> {
        let words = words(rest);
        let mut node = root;
        let mut path = String::from("bcode");
        for word in &words {
            let Some(sub) = node.find_subcommand(&word.text).filter(|_| !word.quoted) else {
                // Sessions are allowed to delegate to some roles, not to all.
                let role = path == "bcode delegate" && !word.text.contains('<');
                return role.then(|| format!("{path} {}", word.text));
            };
            node = sub;
            path = format!("{path} {}", word.text);
            if node.get_subcommands().next().is_none() && word.text != "delegate" {
                return Some(path);
            }
        }
        None
    }

    /// The commands written as code in a text.
    fn commands_written(root: &Command, text: &str) -> Vec<String> {
        let lines = command_lines(text).into_iter().filter(|(code, _)| *code);
        lines.filter_map(|(_, rest)| command_named(root, &rest)).collect()
    }

    fn root() -> Command {
        let mut root = Args::command();
        root.build();
        root
    }

    #[test]
    fn every_skill_directory_is_delivered() {
        let skills = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../skills");
        let dirs: BTreeSet<String> = std::fs::read_dir(&skills)
            .unwrap()
            .flatten()
            .filter(|entry| entry.path().is_dir())
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .collect();
        let delivered: BTreeSet<String> =
            bc_core::DELIVERED_SKILLS.iter().map(|name| name.to_string()).collect();
        assert_eq!(dirs, delivered, "every directory of skills/ is given to sessions, and only those");
        for name in bc_core::DELIVERED_SKILLS {
            let text = std::fs::read_to_string(skills.join(name).join("SKILL.md")).unwrap();
            assert!(text.starts_with(&format!("---\nname: {name}\n")), "{name} has its own name");
        }
    }

    #[test]
    fn prompts_and_skills_name_only_skills_that_exist() {
        for (name, text) in texts() {
            for skill in skills_named(&text) {
                assert!(bc_core::DELIVERED_SKILLS.contains(&skill.as_str()), "{name} names `{skill}`");
            }
        }
    }

    #[test]
    fn prompts_and_skills_write_only_commands_that_exist() {
        let problems = problems_in_commands();
        assert!(problems.is_empty(), "{problems:#?}");
    }

    #[test]
    fn the_allowed_commands_exist() {
        for allowed in bc_core::ALLOWED_COMMANDS {
            let rest =
                allowed.strip_prefix("bcode ").unwrap_or_else(|| panic!("{allowed} starts with bcode"));
            let named = check_line(&root(), rest, true).unwrap_or_else(|e| panic!("{allowed}: {e}"));
            assert!(named >= 1, "{allowed} names a command");
        }
    }

    /// The roles that are told a prompt. None if it is for a session, or for
    /// nobody that runs commands.
    fn roles_told(prompt: &str) -> Vec<&str> {
        if let Some(role) = prompt.strip_prefix("role.") {
            return vec![role];
        }
        match prompt {
            "workflow.review_brief" => vec!["review"],
            "workflow.tests_brief" => vec!["tests"],
            "workflow.custom_brief" => vec!["step", "step-edit"],
            "workflow.commit_brief" | "workflow.commit_repo" => vec!["commit"],
            "plan.stage" | "plan.resume" | "plan.fix" | "plan.checkpoint" => vec!["implement"],
            "plan.conflict" => vec!["merge"],
            "memory.extract" => vec!["memory"],
            "memory.scan" => vec!["memory-scan"],
            "agent.handoff" | "agent.messages" => {
                vec!["review", "tests", "read", "analyze", "implement", "explore"]
            }
            other => {
                assert!(!other.ends_with("_brief"), "say which role is told {other}");
                vec![]
            }
        }
    }

    /// Whether `command` is one of `allowed` or goes under one of them.
    fn covers<'a>(allowed: impl IntoIterator<Item = &'a str>, command: &str) -> bool {
        allowed
            .into_iter()
            .any(|one| command.strip_prefix(one).is_some_and(|rest| rest.is_empty() || rest.starts_with(' ')))
    }

    fn may_run(role: &Role, command: &str) -> bool {
        role.runs_commands()
            || covers(
                role.allowed.iter().filter_map(|tool| tool.strip_prefix("Bash(")?.strip_suffix(":*)")),
                command,
            )
    }

    /// An agent has nobody to ask: a command that it is told to run and is not
    /// allowed is refused, and its work ends without a result.
    #[test]
    fn agents_may_run_every_command_that_their_prompts_tell_them() {
        let root = root();
        let mut refused = vec![];
        for prompt in Prompts::list() {
            for role in roles_told(prompt.key) {
                let role = Role::find(role).unwrap_or_else(|| panic!("there is no role {role}"));
                let commands = commands_written(&root, prompt.default);
                let missing = commands.iter().filter(|command| !may_run(&role, command));
                refused.extend(missing.map(|command| format!("{}: {command} ({})", role.name, prompt.key)));
            }
        }
        assert!(refused.is_empty(), "{refused:#?}");
    }

    #[test]
    fn only_the_review_may_answer_the_criteria_without_running_anything_else() {
        let may = |role: &str| may_run(&Role::find(role).unwrap(), "bcode criterion");
        assert!(may("review"));
        for role in ["read", "explore", "analyze", "commit", "memory"] {
            assert!(!may(role), "{role}");
        }
    }

    /// The ones that a session has to ask the user for: they decide for the
    /// user, or start something that changes files.
    const ASKED: [&str; 11] = [
        "bcode config set",
        "bcode delegate tests",
        "bcode plan answer",
        "bcode plan retry",
        "bcode plan start",
        "bcode plan submit",
        "bcode plan switch",
        "bcode queue add",
        "bcode workflow approve",
        "bcode workflow skip",
        "bcode workflow check",
    ];

    #[test]
    fn sessions_may_run_every_command_that_the_skills_tell_them() {
        let root = root();
        let mut refused = vec![];
        for (name, text) in texts().iter().filter(|(name, _)| name.starts_with("skill ")) {
            let commands = commands_written(&root, text);
            let missing =
                commands.iter().filter(|c| !covers(bc_core::ALLOWED_COMMANDS, c) && !covers(ASKED, c));
            refused.extend(missing.map(|command| format!("{name}: {command}")));
        }
        assert!(refused.is_empty(), "{refused:#?}");
    }

    #[test]
    fn a_wrong_command_or_flag_is_found() {
        let root = root();
        assert!(check_line(&root, "note add --kind risk \"x\"", true).is_ok());
        assert!(check_line(&root, "delegate read --path a --brief \"x\"", true).is_ok());
        assert!(check_line(&root, "ask - <<'EOF'", true).is_ok());
        assert!(check_line(&root, "config general set check-updates off", true).is_ok());
        assert!(check_line(&root, "bogus --help", true).is_err());
        assert!(check_line(&root, "note frobnicate", true).is_err());
        assert!(check_line(&root, "ask \"x\" --frobnicate", true).is_err());
        assert!(check_line(&root, "ask \"x\" -z", true).is_err());
        assert!(check_line(&root, "bogus is not a command in prose", false).is_ok());
    }
}

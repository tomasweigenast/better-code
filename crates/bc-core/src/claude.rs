//! How Claude Code is started so that it reports to the core.

use std::path::{Path, PathBuf};

use bc_agents::HOOKED_TOOLS;
use bc_proto::{Project, Session};
use serde_json::{Value, json};

use crate::Config;

/// Hooks for every tool (`true`) or that are not about tools.
const HOOKS: [(&str, bool); 9] = [
    ("SessionStart", false),
    ("UserPromptSubmit", false),
    ("PreToolUse", true),
    ("PostToolUse", true),
    ("PermissionRequest", true),
    ("Notification", false),
    ("PreCompact", false),
    ("Stop", false),
    ("SessionEnd", false),
];

/// The skills that better-code gives its sessions: their directories in `skills/`.
/// Every directory there must be one of them.
pub const SKILLS: [&str; 4] = ["bcode", "bcode-messages", "bcode-plan", "bcode-memory"];
/// Only while there is a memory.
const MEMORY_SKILL: &str = "bcode-memory";
const MANIFEST: &str = ".claude-plugin/plugin.json";
const DESCRIPTION: &str = "How to work inside a better-code session: ask the user, leave notes, delegate, write to agents, plan work in stages, and remember what matters of each project";

/// The text of a skill, compiled in: it is always the one of this version.
fn skill_text(name: &str) -> &'static str {
    match name {
        "bcode" => include_str!("../../../skills/bcode/SKILL.md"),
        "bcode-messages" => include_str!("../../../skills/bcode-messages/SKILL.md"),
        "bcode-plan" => include_str!("../../../skills/bcode-plan/SKILL.md"),
        "bcode-memory" => include_str!("../../../skills/bcode-memory/SKILL.md"),
        other => panic!("{other} is not a skill that better-code gives"),
    }
}

fn plugin_dir(home: &Path) -> PathBuf {
    home.join("plugin")
}

/// Puts the plugin where sessions read it from. Its version is the one of better-code.
pub fn write_plugin(home: &Path, memory: bool) -> std::io::Result<()> {
    let names: Vec<&str> = SKILLS.into_iter().filter(|name| memory || *name != MEMORY_SKILL).collect();
    let manifest = json!({
        "name": "better-code",
        "description": DESCRIPTION,
        "version": env!("CARGO_PKG_VERSION"),
        "author": {"name": "better-code"},
        "skills": names.iter().map(|name| format!("./{name}")).collect::<Vec<_>>(),
    });
    let files = names
        .iter()
        .map(|name| (format!("{name}/SKILL.md"), skill_text(name).to_owned()))
        .chain([(MANIFEST.to_owned(), format!("{manifest:#}\n"))]);
    for (name, text) in files {
        let file = plugin_dir(home).join(name);
        std::fs::create_dir_all(file.parent().unwrap_or(home))?;
        std::fs::write(file, text)?;
    }
    Ok(())
}

/// What sessions run without asking: it only talks to the user, to other
/// agents or reads. An agent that changes files needs the user's permission,
/// or it would be a way around the one of the session.
pub const ALLOWED: [&str; 37] = [
    "bcode ask",
    "bcode ready",
    "bcode checks",
    "bcode diff",
    "bcode propose",
    "bcode plan new",
    "bcode plan put",
    "bcode plan show",
    "bcode plan path",
    "bcode plan validate",
    "bcode plan ls",
    "bcode plan status",
    "bcode plan logs",
    "bcode plan --help",
    "bcode project ls",
    "bcode queue ls",
    "bcode workflow status",
    "bcode questions",
    "bcode note",
    "bcode message",
    "bcode result",
    "bcode agents ls",
    "bcode agents log",
    "bcode agents wait",
    "bcode backends ls",
    "bcode memory status",
    "bcode memory search",
    "bcode memory get",
    "bcode memory ls",
    "bcode memory propose",
    "bcode memory pending",
    "bcode memory context",
    "bcode memory log",
    "bcode delegate read",
    "bcode delegate analyze",
    "bcode delegate explore",
    "bcode delegate review",
];

/// Settings only for this session: nothing is written in the project.
fn settings(bc: &Path) -> Value {
    let bc = quote(&bc.to_string_lossy());
    let hooks = HOOKS.iter().map(|&(event, tools)| {
        let mut hook = json!({"type": "command", "command": format!("{bc} hook {event}")});
        if event == "PermissionRequest" {
            // It waits for the user. In seconds: a week.
            hook["timeout"] = (7 * 24 * 3600).into();
        }
        let mut group = json!({"hooks": [hook]});
        if tools {
            group["matcher"] = "*".into();
        }
        (event.to_owned(), json!([group]))
    });
    json!({
        "permissions": {"allow": ALLOWED.map(|command| format!("Bash({command}:*)")).as_slice()},
        "hooks": hooks.collect::<serde_json::Map<_, _>>(),
        "statusLine": {"type": "command", "command": format!("{bc} statusline"), "padding": 0},
        // Nothing about tools in the user's history.
        "attribution": {"commit": "", "pr": "", "sessionUrl": false},
        // Draws exactly the size of the terminal, on the alternate screen.
        "tui": "fullscreen",
        // Follows our terminals, whatever the user has for others.
        "theme": "auto",
    })
}

/// The hooks of an agent: `guarded` is one that can only change some folders,
/// and `gets_mail` one that a session can write to.
pub fn agent_hooks(bc: &Path, guarded: bool, gets_mail: bool) -> serde_json::Map<String, Value> {
    let bc = quote(&bc.to_string_lossy());
    let hook = |event: &str, tools: &str| {
        let command = format!("{bc} hook {event}");
        json!([{"matcher": tools, "hooks": [{"type": "command", "command": command}]}])
    };
    let mut hooks = serde_json::Map::new();
    let reads = if guarded { format!("Read|{}", HOOKED_TOOLS.join("|")) } else { "Read|Bash".into() };
    hooks.insert("PreToolUse".into(), hook("PreToolUse", &reads));
    if guarded {
        hooks.insert("PostToolUse".into(), hook("PostToolUse", "Bash"));
    }
    if gets_mail {
        hooks.insert("PostToolUse".into(), hook("PostToolUse", "*"));
        hooks.insert("Stop".into(), hook("Stop", "*"));
    }
    [("hooks".to_owned(), hooks.into())].into_iter().collect()
}

fn quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', r"'\''"))
}

/// Whether Claude Code has saved the conversation: it does with the first
/// prompt, and refuses to resume one that it does not have.
pub fn has_conversation(claude_dir: &Path, id: &str) -> bool {
    let file = format!("{id}.jsonl");
    std::fs::read_dir(claude_dir.join("projects"))
        .is_ok_and(|dirs| dirs.flatten().any(|dir| dir.path().join(&file).is_file()))
}

/// Arguments with which the user chooses the conversation.
pub fn chooses_conversation(args: &[String]) -> bool {
    let names = ["--resume", "-r", "--continue", "-c", "--session-id", "--from-pr"];
    args.iter().any(|a| names.contains(&a.split('=').next().unwrap_or_default()))
}

/// The folders of a project that `cwd` is not in.
pub fn other_folders<'a>(project: &'a Project, cwd: &Path) -> Vec<&'a PathBuf> {
    project.folders.iter().map(|f| &f.path).filter(|p| !cwd.starts_with(p) && p.is_dir()).collect()
}

/// The command for a session. It continues `session.claude_id` if that
/// conversation exists, or else starts it with that id. `others` are the
/// directories that it may use besides its own.
pub fn command(config: &Config, others: &[PathBuf], session: &Session, args: &[String]) -> Vec<String> {
    let mut command = config.claude.clone();
    if !others.is_empty() {
        // Takes every argument up to the next option, so it goes first.
        command.push("--add-dir".into());
        command.extend(others.iter().map(|p| p.to_string_lossy().into_owned()));
    }
    command.extend(["--settings".into(), settings(&config.bc).to_string()]);
    command.extend(["--plugin-dir".into(), plugin_dir(&config.home).to_string_lossy().into_owned()]);
    if let Some(id) = &session.claude_id {
        let option = if has_conversation(&config.claude_dir, id) { "--resume" } else { "--session-id" };
        command.extend([option.into(), id.clone()]);
    }
    if let Some(name) = &session.name {
        command.extend(["--name".into(), name.clone()]);
    }
    command.extend(args.iter().cloned());
    command
}

#[cfg(test)]
mod tests {
    use super::*;
    use bc_proto::{Folder, SessionKind, SessionStatus, Usage};

    fn case(dir: &Path) -> (Config, Project, Session) {
        let folder = |id, name: &str| {
            let path = dir.join(name);
            std::fs::create_dir_all(&path).unwrap();
            Folder { id, alias: name.into(), path, repo: None, primary: id == 1 }
        };
        let config = Config {
            home: dir.into(),
            claude: vec!["claude".into()],
            claude_dir: dir.join("claude"),
            shell: "sh".into(),
            bc: "/Applications/it's here/bcode".into(),
            env: Some(vec![]),
            silent_start: std::time::Duration::MAX,
            idle_timeout: Some(std::time::Duration::MAX),
            settle: std::time::Duration::ZERO,
            clear_timeout: std::time::Duration::ZERO,
            caffeinate: None,
            telegram_api: String::new(),
        };
        let mut folders = vec![folder(1, "api"), folder(2, "web"), folder(3, "docs")];
        folders.push(Folder { path: dir.join("missing"), ..folders[0].clone() });
        let project = Project { id: 1, name: "p".into(), folders, config: Default::default(), created_at: 0 };
        let session = Session {
            id: "a".into(),
            project: 1,
            folder: 1,
            kind: SessionKind::Claude,
            name: None,
            title: None,
            cwd: dir.join("api/src"),
            status: SessionStatus::Running,
            claude_id: Some("id-1".into()),
            plan: None,
            usage: Usage::default(),
            started_at: 0,
            ended_at: None,
            live: Default::default(),
        };
        (config, project, session)
    }

    #[test]
    fn starts_or_continues_a_conversation() {
        let dir = tempfile::tempdir().unwrap();
        let (config, project, mut session) = case(dir.path());
        let path = |name: &str| dir.path().join(name).to_string_lossy().into_owned();
        let others: Vec<_> = other_folders(&project, &session.cwd).into_iter().cloned().collect();
        let args = command(&config, &others, &session, &["--model".into(), "opus".into()]);
        assert_eq!(
            args[..5],
            ["claude".into(), "--add-dir".into(), path("web"), path("docs"), "--settings".into()]
        );
        assert_eq!(args[6..8], ["--plugin-dir".into(), path("plugin")]);
        assert_eq!(args[8..], ["--session-id", "id-1", "--model", "opus"]);

        let conversations = dir.path().join("claude/projects/-tmp-api");
        std::fs::create_dir_all(&conversations).unwrap();
        std::fs::write(conversations.join("id-1.jsonl"), "").unwrap();
        session.name = Some("arreglos".into());
        let args = command(&config, &others, &session, &[]);
        assert_eq!(args[8..], ["--resume", "id-1", "--name", "arreglos"]);
    }

    #[test]
    fn the_plugin_has_the_skills_that_are_of_use() {
        let dir = tempfile::tempdir().unwrap();
        let plugin = plugin_dir(dir.path());
        // An old one is replaced.
        for (memory, expected) in [
            (true, vec!["bcode", "bcode-messages", "bcode-plan", "bcode-memory"]),
            (false, vec!["bcode", "bcode-messages", "bcode-plan"]),
        ] {
            write_plugin(dir.path(), memory).unwrap();
            let manifest = std::fs::read(plugin.join(MANIFEST)).unwrap();
            let manifest: Value = serde_json::from_slice(&manifest).unwrap();
            let skills = manifest["skills"].as_array().unwrap();
            let names = skills.iter().map(|skill| skill.as_str().unwrap().trim_start_matches("./"));
            assert_eq!(names.clone().collect::<Vec<_>>(), expected);
            for name in names {
                let text = std::fs::read_to_string(plugin.join(name).join("SKILL.md")).unwrap();
                assert!(text.starts_with(&format!("---\nname: {name}\n")), "{name}");
            }
        }
    }

    #[test]
    fn only_agents_that_read_start_without_asking() {
        for role in bc_agents::Role::all() {
            let allowed = ALLOWED.contains(&format!("bcode delegate {}", role.name).as_str());
            assert!(!(role.edits && allowed), "{}", role.name);
        }
    }

    #[test]
    fn hooks_survive_spaces_and_quotes_in_the_path() {
        let settings = settings(Path::new("/Applications/it's here/bcode"));
        let command = settings.pointer("/hooks/Stop/0/hooks/0/command").unwrap();
        assert_eq!(command, r"'/Applications/it'\''s here/bcode' hook Stop");
        assert_eq!(settings.pointer("/hooks/PreToolUse/0/matcher").unwrap(), "*");
        assert_eq!(settings.pointer("/hooks/Stop/0/matcher"), None);
    }

    #[test]
    fn notices_when_the_user_chooses_the_conversation() {
        let check =
            |args: &[&str]| chooses_conversation(&args.iter().map(|s| s.to_string()).collect::<Vec<_>>());
        assert!(check(&["--model", "opus", "--resume=x"]));
        assert!(check(&["-c"]));
        assert!(!check(&["--model", "opus", "continue"]));
    }
}

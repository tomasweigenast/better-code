//! Every prompt that better-code sends to an agent. The defaults are the files
//! in `prompts/`; the user can replace each of them.
//!
//! They are Jinja templates: `{{ name }}`, `{% if name %}…{% endif %}`. All
//! variables are strings, empty if there is nothing to say.

use std::collections::{BTreeMap, HashMap};

use anyhow::{Context, Result, bail, ensure};
use minijinja::{Environment, UndefinedBehavior, Value};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Prompt {
    pub key: &'static str,
    /// When it is used, for the user.
    pub description: &'static str,
    pub default: &'static str,
    pub variables: &'static [&'static str],
}

macro_rules! prompts {
    ($($key:literal ($($variable:literal),*) $description:literal,)*) => {
        &[$(Prompt {
            key: $key,
            description: $description,
            default: include_str!(concat!("../prompts/", $key, ".md")),
            variables: &[$($variable),*],
        }),*]
    };
}

/// To add one, write its file and list it here.
const PROMPTS: &[Prompt] = prompts! {
    "agent.acp_permissions" ("commands", "strict")
        "Added to the brief of the tests agent with an ACP backend: what it may do without asking.",
    "agent.files" ("question", "files")
        "Brief of the read agent: the question and the selected files.",
    "agent.handoff" ("brief", "from", "reason", "changes", "tools", "messages")
        "Brief of an agent that takes over the work of another one that hung, hit a usage limit or was switched by the user.",
    "agent.messages" ()
        "Goes before the brief of an agent that a session delegated to: how they write to each other.",
    "hooks.checks_running" ("checks")
        "Told to Claude when the user writes to a session while the checks of its work run.",
    "hooks.commit_guard" ("place", "text")
        "Reason shown to Claude when a commit message or a pull request tells that an AI was there.",
    "hooks.deny_agent" ()
        "Reason shown to Claude when a native subagent is blocked (forced delegation).",
    "hooks.deny_ask" ()
        "Reason shown to Claude when AskUserQuestion is blocked in a session (questions go through bcode ask).",
    "hooks.read_guard" ("file", "min_lines")
        "Reason shown to Claude when the read guard blocks an unbounded read of a big file.",
    "hooks.write_guard" ("file", "folders")
        "Reason shown to Claude when it tries to write a plan.yml file, into better-code's data or, in a plan stage, outside its folders.",
    "memory.context" ("items", "count")
        "Goes before what an agent is asked, or at the start of a session: what is remembered of the project.",
    "memory.extract" ("transcript", "existing", "rejected", "rules", "folders", "max")
        "Brief of the memory agent, that looks for memories to propose in work that ended.",
    "memory.keywords" ()
        "System prompt of the model that writes the keywords of memories that have none (bcode memory keywords --fill). It answers JSON: {\"<number>\": \"...\"}.",
    "memory.pick" ("max")
        "System prompt of the model that chooses the memories relevant to a search. It answers JSON: {\"ids\": [...]}.",
    "memory.pick_user" ("query", "memories")
        "What that model is asked: the search, and the numbered memories.",
    "memory.rewrite" ()
        "System prompt of the model that turns a search into keywords, for a project with too many memories. It answers JSON: {\"keywords\": [...]}.",
    "memory.scan" ("focus", "folders", "existing", "max")
        "Brief of the agent that looks for memories to propose in the files of a project.",
    "messages.to_agent" ("text")
        "Wraps what a session writes to an agent that it delegated to.",
    "messages.to_session" ("text")
        "Wraps what agents write to the session that delegated to them, and the news that they ended.",
    "plan.checkpoint" ("prompt", "stages")
        "What the checks of a checkpoint stage are told that was asked.",
    "plan.conflict" ("title", "files", "left", "instructions", "prompt")
        "Brief of the agent that solves the conflicts between the stages of a plan.",
    "plan.fix" ("text", "summary", "prompt")
        "Wraps a correction for an agent that does not know what the stage was about.",
    "plan.resume" ("changes", "summary", "prompt")
        "Sent to whoever goes on with a stage that somebody else left unfinished.",
    "plan.stage" ("prompt", "folders", "others", "tests_by", "criteria")
        "What a stage is told: its prompt, where it works, and who writes the tests.",
    "role.analyze" ()
        "System prompt of the analyze agent (project-wide question on a read-only snapshot).",
    "role.commit" ()
        "System prompt of the agent that writes the commit messages.",
    "role.explore" ()
        "System prompt of the explore agent.",
    "role.implement" ()
        "System prompt of the implement agent (headless plan stages, bcode delegate implement).",
    "role.memory" ()
        "System prompt of the memory agent: it extracts memories from a finished run and recalls them when asked.",
    "role.memory-scan" ()
        "System prompt of the agent that analyzes a codebase to propose memories.",
    "role.merge" ()
        "System prompt of the agent that resolves merge conflicts between plan stages.",
    "role.read" ()
        "System prompt of the read agent (question about selected files).",
    "role.review" ()
        "System prompt of the review agent (bcode delegate review, workflow and plan checks).",
    "role.step" ()
        "System prompt of a custom workflow step that may not edit files (its instructions come in the brief).",
    "role.step-edit" ()
        "System prompt of a custom workflow step that may edit files.",
    "role.tests" ()
        "System prompt of the tests agent.",
    "workflow.commit_brief" ("repos", "prompt", "summary")
        "Brief of the agent that writes the commit messages, once the checks are over.",
    "workflow.commit_repo" ("name", "root", "files", "log", "diff")
        "What that brief says of each repository. The patches in it may be cut.",
    "workflow.compact" ("checks")
        "Instructions for /compact when a session is compacted while its checks run. Keep it on one line.",
    "workflow.continue" ()
        "Sent to a session whose turn was cut because better-code stopped.",
    "workflow.custom_brief" ("name", "instructions", "repos", "before", "prompt", "summary", "settled")
        "Brief of a check that the user defined.",
    "workflow.decide_checks" ()
        "Sent to the session when you leave it to the agent whether the checks run again.",
    "workflow.fix" ("checks", "findings")
        "Sent to the session when a check finds a risk or failing tests.",
    "workflow.ready" ()
        "Added to everything that asks a session for work: how it says that it finished.",
    "workflow.reject" ("feedback")
        "Sent to the session when you reject its work with a comment.",
    "workflow.reject_empty" ()
        "Sent to the session when you reject its work without a comment.",
    "workflow.review_brief" ("repos", "before", "prompt", "summary", "criteria", "settled", "dismissed")
        "Brief of the review check.",
    "workflow.tests_brief" ("tests_by", "whole", "repos", "before", "prompt", "summary", "criteria", "settled")
        "Brief of the tests check.",
};

/// The prompts with the user's changes.
#[derive(Clone, Debug, Default)]
pub struct Prompts {
    overrides: HashMap<String, String>,
}

impl Prompts {
    /// Agents must keep working when an override is wrong: its default is used
    /// instead. Check them with [`Prompts::validate`] to tell the user.
    pub fn new(overrides: HashMap<String, String>) -> Self {
        let valid = |(key, text): &(String, String)| Self::validate(key, text).is_ok();
        Self { overrides: overrides.into_iter().filter(valid).collect() }
    }

    /// Every prompt, by key.
    pub fn list() -> &'static [Prompt] {
        PROMPTS
    }

    pub fn get(key: &str) -> Option<&'static Prompt> {
        PROMPTS.iter().find(|p| p.key == key)
    }

    /// Checks a text that would replace the default of `key`.
    pub fn validate(key: &str, text: &str) -> Result<()> {
        let prompt = Self::get(key).with_context(|| format!("unknown prompt \"{key}\""))?;
        ensure!(!text.trim().is_empty(), "{key}: the prompt is empty");
        let environment = environment();
        let template = environment.template_from_named_str(key, text)?;
        let mut unknown: Vec<String> = template.undeclared_variables(false).into_iter().collect();
        unknown.retain(|name| !prompt.variables.contains(&name.as_str()));
        unknown.sort();
        if !unknown.is_empty() {
            let valid = match prompt.variables {
                [] => "it has none".into(),
                names => format!("available: {}", names.join(", ")),
            };
            bail!("{key}: unknown variable {} ({valid})", unknown.join(", "));
        }
        // Unknown filters and the like only show up when rendering.
        let sample: BTreeMap<_, _> = prompt.variables.iter().map(|name| (*name, Value::from("x"))).collect();
        template.render(sample)?;
        Ok(())
    }

    /// The text of `key` in use, not rendered.
    pub fn text(&self, key: &str) -> Option<&str> {
        self.overrides.get(key).map(String::as_str).or_else(|| Self::get(key).map(|p| p.default))
    }

    /// Variables that are not given are empty.
    pub fn render(&self, key: &str, variables: &[(&str, &str)]) -> Result<String> {
        let prompt = Self::get(key).with_context(|| format!("unknown prompt \"{key}\""))?;
        let mut values: BTreeMap<_, _> =
            prompt.variables.iter().map(|name| (*name, Value::from(""))).collect();
        for (name, value) in variables {
            let known = values.get_mut(name).with_context(|| format!("{key} has no variable \"{name}\""))?;
            *known = Value::from(*value);
        }
        let values = Value::from(values);
        let render = |text| environment().render_str(text, values.clone()).map(|text| text.trim().to_owned());
        if let Some(Ok(text)) = self.overrides.get(key).map(|text| render(text)) {
            return Ok(text);
        }
        render(prompt.default).with_context(|| format!("rendering {key}"))
    }
}

fn environment() -> Environment<'static> {
    let mut environment = Environment::new();
    environment.set_undefined_behavior(UndefinedBehavior::Strict);
    // Tags on lines of their own leave no empty lines.
    if let Ok(syntax) = environment.syntax().to_builder().trim_blocks(true).lstrip_blocks(true).build() {
        environment.set_syntax(syntax);
    }
    environment
}

#[cfg(test)]
mod tests {
    use super::*;

    fn overriding(key: &str, text: &str) -> Prompts {
        Prompts::new(HashMap::from([(key.into(), text.into())]))
    }

    #[test]
    fn defaults_are_valid_and_use_all_their_variables() {
        for prompt in Prompts::list() {
            Prompts::validate(prompt.key, prompt.default).unwrap();
            for name in prompt.variables {
                assert!(prompt.default.contains(name), "{} does not use {name}", prompt.key);
            }
        }
        assert!(Prompts::list().is_sorted_by_key(|p| p.key));
    }

    #[test]
    fn every_file_is_listed() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("prompts");
        let mut files: Vec<_> = std::fs::read_dir(dir)
            .unwrap()
            .map(|f| f.unwrap().file_name().into_string().unwrap())
            .filter_map(|f| f.strip_suffix(".md").map(str::to_owned))
            .collect();
        files.sort();
        assert_eq!(files, Prompts::list().iter().map(|p| p.key).collect::<Vec<_>>());
    }

    #[test]
    fn leaves_out_what_is_empty() {
        let text =
            Prompts::default().render("agent.handoff", &[("brief", "do X"), ("from", "codex")]).unwrap();
        assert!(text.starts_with("Another agent (codex) was doing this task and stopped. Go on"));
        assert!(text.ends_with("before you edit.\n\n---\n\nOriginal task:\ndo X"), "{text}");
        let text = Prompts::default()
            .render(
                "agent.handoff",
                &[("reason", "usage limit"), ("tools", "- Bash: ls"), ("messages", "hi")],
            )
            .unwrap();
        assert!(text.contains("and stopped (usage limit). "), "{text}");
        assert!(
            text.contains("agent used:\n- Bash: ls\n\nLast messages of the previous agent:\nhi\n\n---"),
            "{text}"
        );
    }

    #[test]
    fn values_are_not_templates_nor_html() {
        let brief = "{{ from }} <b> & \"{% if %}\"";
        let text = Prompts::default().render("agent.handoff", &[("brief", brief)]).unwrap();
        assert!(text.ends_with(brief), "{text}");
    }

    #[test]
    fn overrides_replace_the_default() {
        let prompts = overriding("hooks.write_guard", "  Not {{ file }}!\n");
        assert_eq!(prompts.render("hooks.write_guard", &[("file", "a")]).unwrap(), "Not a!");
        assert_eq!(prompts.text("hooks.write_guard"), Some("  Not {{ file }}!\n"));
        assert_eq!(prompts.text("role.read"), Prompts::get("role.read").map(|p| p.default));
    }

    #[test]
    fn wrong_overrides_say_why_and_leave_the_default() {
        for (text, message) in [
            ("{{ nope }} {{ file }}", "hooks.read_guard: unknown variable nope (available: file, min_lines)"),
            ("{{ file", "syntax error"),
            ("{{ file | nope }}", "unknown filter"),
            (" \n", "hooks.read_guard: the prompt is empty"),
        ] {
            let error = Prompts::validate("hooks.read_guard", text).unwrap_err().to_string();
            assert!(error.contains(message), "{error}");
            let rendered =
                overriding("hooks.read_guard", text).render("hooks.read_guard", &[("file", "a.go")]);
            assert!(rendered.unwrap().starts_with("Big file (a.go,"));
        }
        let error = Prompts::validate("role.read", "{{ x }}").unwrap_err().to_string();
        assert_eq!(error, "role.read: unknown variable x (it has none)");
        assert!(Prompts::validate("nope", "x").is_err());
    }

    #[test]
    fn rejects_what_the_prompt_does_not_have() {
        assert!(Prompts::default().render("nope", &[]).is_err());
        let error = Prompts::default().render("role.read", &[("file", "a")]).unwrap_err().to_string();
        assert_eq!(error, "role.read has no variable \"file\"");
    }

    #[test]
    fn who_commits_does_not_talk_about_us() {
        let text = Prompts::default().render("role.commit", &[]).unwrap();
        assert!(text.contains("never mention better-code, bcode, plans, stages, agents or AI"));
    }

    #[test]
    fn the_brief_of_the_tests_says_who_writes_them() {
        for (who, text) in [
            ("check", "You own the tests"),
            ("implementer", "Whoever implemented it already wrote tests"),
            ("", "don't duplicate them: fill the gaps"),
        ] {
            let brief = Prompts::default().render("workflow.tests_brief", &[("tests_by", who)]).unwrap();
            assert!(brief.contains(text), "{brief}");
            assert!(!brief.contains("Original prompt:") && !brief.contains("\n\n\n"), "{brief}");
        }
    }

    #[test]
    fn only_the_end_of_a_plan_runs_the_whole_suite() {
        let brief = |whole| Prompts::default().render("workflow.tests_brief", &[("whole", whole)]).unwrap();
        assert!(
            brief("").contains("Run only the new tests") && !brief("").contains("run the whole suite of")
        );
        assert!(brief("yes").contains("run the whole suite of") && !brief("yes").contains("Run only"));
        let stage = |by| Prompts::default().render("plan.stage", &[("tests_by", by)]).unwrap();
        assert!(
            stage("implementer").contains("Run only the tests") && stage("").contains("Run only the tests")
        );
        assert!(!stage("check").contains("Run only the tests"), "the tests agent runs them");
    }

    #[test]
    fn briefs_carry_what_was_asked() {
        let variables = [("prompt", "do X"), ("summary", "did X"), ("before", "- a.rs"), ("repos", "- api")];
        let brief = Prompts::default().render("workflow.review_brief", &variables).unwrap();
        assert!(
            brief.starts_with("Review the changes of the repository that `bcode diff` lists.\n\nThe project"),
            "{brief}"
        );
        assert!(
            brief.ends_with("Original prompt:\ndo X\n\nWhat the author says it did. Check it against the diff, it is not a fact:\ndid X"),
            "{brief}"
        );
        assert!(brief.contains("`bcode diff <file>"), "{brief}");
        let variables = [("name", "api"), ("root", "/api"), ("files", "- M a.rs"), ("diff", "+x")];
        let repo = Prompts::default().render("workflow.commit_repo", &variables).unwrap();
        assert_eq!(repo, "## api (/api)\n\nFiles:\n- M a.rs\n\nChanges:\n+x");
        let compact = Prompts::default().render("workflow.compact", &[("checks", "review")]).unwrap();
        assert!(!compact.contains('\n'), "it is typed after /compact");
    }

    #[test]
    fn a_session_is_told_how_to_say_that_it_finished() {
        let ready = Prompts::default().render("workflow.ready", &[]).unwrap();
        assert!(ready.contains("`bcode ready \"") && !ready.contains("BC_READY"));
    }

    /// How many characters each prompt may have, without its variables (about
    /// four a token). Every prompt is sent to an agent or a session, so one that
    /// grows past its budget is noticed here: if the text is needed, raise the
    /// budget; if not, shorten it. The budgets have room for normal changes.
    const BUDGETS: &[(&str, usize)] = &[
        ("agent.acp_permissions", 600),
        ("agent.files", 200),
        ("agent.handoff", 500),
        ("agent.messages", 900),
        ("hooks.checks_running", 1100),
        ("hooks.commit_guard", 400),
        ("hooks.deny_agent", 500),
        ("hooks.deny_ask", 700),
        ("hooks.read_guard", 500),
        ("hooks.write_guard", 500),
        ("memory.context", 500),
        ("memory.extract", 2400),
        ("memory.keywords", 700),
        ("memory.pick", 600),
        ("memory.pick_user", 200),
        ("memory.rewrite", 400),
        ("memory.scan", 2500),
        ("messages.to_agent", 200),
        ("messages.to_session", 200),
        ("plan.checkpoint", 400),
        ("plan.conflict", 1100),
        ("plan.fix", 300),
        ("plan.resume", 500),
        ("plan.stage", 700),
        ("role.analyze", 700),
        ("role.commit", 900),
        ("role.explore", 600),
        ("role.implement", 2700),
        ("role.memory", 600),
        ("role.memory-scan", 500),
        ("role.merge", 600),
        ("role.read", 600),
        ("role.review", 2900),
        ("role.step", 1700),
        ("role.step-edit", 1800),
        ("role.tests", 1500),
        ("workflow.commit_brief", 500),
        ("workflow.commit_repo", 200),
        ("workflow.compact", 800),
        ("workflow.continue", 400),
        ("workflow.custom_brief", 600),
        ("workflow.decide_checks", 700),
        ("workflow.fix", 800),
        ("workflow.ready", 1100),
        ("workflow.reject", 200),
        ("workflow.reject_empty", 200),
        ("workflow.review_brief", 500),
        ("workflow.tests_brief", 900),
    ];

    #[test]
    fn no_prompt_grows_past_its_budget_by_accident() {
        assert_eq!(BUDGETS.len(), Prompts::list().len(), "every prompt has a budget");
        for prompt in Prompts::list() {
            let budget = BUDGETS.iter().find(|(key, _)| *key == prompt.key).map(|(_, budget)| *budget);
            let budget = budget.unwrap_or_else(|| panic!("{} has no budget in BUDGETS", prompt.key));
            let size = Prompts::default().render(prompt.key, &[]).unwrap().chars().count();
            assert!(size <= budget, "{} is {size} characters, its budget is {budget}", prompt.key);
        }
    }
}

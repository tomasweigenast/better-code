//! What the branches and the pull requests of a plan are called.

use std::iter;

use bc_proto::{PlanSpec, StageSpec};

/// Where the branches of the stages live.
const PREFIX: &str = "wip";
const SLUG_MAX: usize = 50;
/// The conventional types of a commit.
const TYPES: [&str; 11] =
    ["feat", "fix", "docs", "style", "refactor", "perf", "test", "build", "ci", "chore", "revert"];

/// The branch of every stage of a plan with this id, in the order of the
/// stages.
pub fn stage_branches(id: &str, spec: &PlanSpec) -> Vec<String> {
    spec.stages.iter().map(|stage| format!("{PREFIX}/{id}-{}", stage.id)).collect()
}

/// Whether git could not have this branch together with the ones of the
/// stages, whatever number the id of the plan gets.
pub(super) fn is_taken(branch: &str, spec: &PlanSpec) -> bool {
    let (branch, name) = (branch.to_lowercase(), spec.name.to_lowercase());
    let Some(rest) = branch.strip_prefix(PREFIX) else { return false };
    let Some(rest) = rest.strip_prefix('/') else { return rest.is_empty() };
    // A branch cannot be inside of another one.
    let rest = rest.split('/').next().unwrap_or_default();
    let Some(rest) = rest.strip_prefix(&name).and_then(|rest| rest.strip_prefix('-')) else { return false };
    let numbered = rest.split_once('-').filter(|(number, _)| number.parse::<u32>().is_ok());
    let is = |stage: &StageSpec, id: &str| stage.id.to_lowercase() == id;
    spec.stages.iter().any(|stage| is(stage, rest) || numbered.is_some_and(|(_, id)| is(stage, id)))
}

/// The branch of the pull request: `merge.branch`, or one that says what the
/// plan does, like `fix/the-login`.
pub fn pr_branch(spec: &PlanSpec) -> String {
    if let Some(branch) = &spec.merge.branch {
        return branch.clone();
    }
    let titles = [Some(&spec.title), spec.merge.pr_title.as_ref()];
    let title = titles.into_iter().flatten().find(|title| !title.is_empty()).unwrap_or(&spec.name);
    let (kind, title) = match conventional(title) {
        Some((kind, title)) => (kind, title),
        None => (usual_type(spec), title.as_str()),
    };
    let slug = Some(slug(title)).filter(|slug| !slug.is_empty()).unwrap_or_else(|| slug(&spec.name));
    format!("{kind}/{slug}")
}

pub fn pr_title(spec: &PlanSpec) -> String {
    let own = spec.merge.pr_title.clone();
    own.unwrap_or_else(|| if spec.title.is_empty() { &spec.name } else { &spec.title }.clone())
}

/// The ones that a plan with this name can have, in the order to try them.
pub fn ids(name: &str) -> impl Iterator<Item = String> {
    let numbered = (2u64..).map(move |n| format!("{name}-{n}"));
    iter::once(name.to_owned()).chain(numbered)
}

/// The type of a conventional title, and what comes after it.
fn conventional(title: &str) -> Option<(&'static str, &str)> {
    let (head, rest) = title.split_once(':')?;
    let head = head.trim().trim_end_matches('!');
    let head = if head.ends_with(')') { head.split_once('(')?.0 } else { head };
    let kind = TYPES.into_iter().find(|kind| kind.eq_ignore_ascii_case(head))?;
    Some((kind, rest))
}

/// The most common one among the commits of the stages; the first one if there
/// are as many of another.
fn usual_type(spec: &PlanSpec) -> &'static str {
    let commits = spec.stages.iter().map(|stage| &stage.commit);
    let messages = commits.flat_map(|commit| commit.message.iter().chain(commit.messages.values()));
    let mut counts: Vec<(&str, usize)> = vec![];
    for (kind, _) in messages.filter_map(|message| conventional(message)) {
        match counts.iter_mut().find(|(other, _)| *other == kind) {
            Some((_, count)) => *count += 1,
            None => counts.push((kind, 1)),
        }
    }
    let most = counts.iter().map(|(_, count)| *count).max();
    counts.iter().find(|(_, count)| Some(*count) == most).map_or("feat", |(kind, _)| kind)
}

/// Lower-case ASCII words joined by dashes.
fn slug(text: &str) -> String {
    let mut plain = String::new();
    for c in text.chars().flat_map(char::to_lowercase) {
        match c {
            _ if c.is_ascii_alphanumeric() => plain.push(c),
            // The accents of letters that come apart from them.
            '\u{300}'..='\u{36f}' => {}
            _ => plain.push_str(fold(c)),
        }
    }
    let mut slug = String::new();
    for word in plain.split(' ').filter(|word| !word.is_empty()) {
        if slug.is_empty() {
            slug = word.chars().take(SLUG_MAX).collect();
        } else if slug.len() + 1 + word.len() <= SLUG_MAX {
            slug = format!("{slug}-{word}");
        } else {
            break;
        }
    }
    slug
}

/// A Latin letter without what ASCII does not have; a space for anything else.
fn fold(c: char) -> &'static str {
    match c {
        'à'..='å' | 'ā' | 'ă' | 'ą' | 'ǎ' | 'ạ'..='ặ' => "a",
        'æ' => "ae",
        'ç' | 'ć' | 'ĉ' | 'ċ' | 'č' => "c",
        'ď' | 'đ' | 'ð' => "d",
        'è'..='ë' | 'ē' | 'ĕ' | 'ė' | 'ę' | 'ě' | 'ẹ'..='ệ' => "e",
        'ĝ' | 'ğ' | 'ġ' | 'ģ' => "g",
        'ĥ' | 'ħ' => "h",
        'ì'..='ï' | 'ĩ' | 'ī' | 'ĭ' | 'į' | 'ı' | 'ỉ' | 'ị' => "i",
        'ĵ' => "j",
        'ķ' => "k",
        'ĺ' | 'ļ' | 'ľ' | 'ŀ' | 'ł' => "l",
        'ñ' | 'ń' | 'ņ' | 'ň' => "n",
        'ò'..='ö' | 'ø' | 'ō' | 'ŏ' | 'ő' | 'ơ' | 'ọ'..='ợ' => "o",
        'œ' => "oe",
        'ŕ' | 'ŗ' | 'ř' => "r",
        'ś' | 'ŝ' | 'ş' | 'š' | 'ș' => "s",
        'ß' => "ss",
        'ţ' | 'ť' | 'ŧ' | 'ț' => "t",
        'þ' => "th",
        'ù'..='ü' | 'ũ' | 'ū' | 'ŭ' | 'ů' | 'ű' | 'ų' | 'ư' | 'ụ'..='ự' => "u",
        'ŵ' => "w",
        'ý' | 'ÿ' | 'ŷ' | 'ỳ'..='ỹ' => "y",
        'ź' | 'ż' | 'ž' => "z",
        _ => " ",
    }
}

#[cfg(test)]
mod tests {
    use super::super::testing::spec;
    use super::*;

    fn titled(title: &str) -> PlanSpec {
        let mut spec = spec("name: m9.1\nstages:\n- {id: a, prompt: p}\n- {id: B, prompt: p}\n");
        spec.title = title.into();
        spec
    }

    #[test]
    fn stages_have_branches() {
        assert_eq!(stage_branches("m9-2", &titled("")), ["wip/m9-2-a", "wip/m9-2-B"]);
    }

    #[test]
    fn some_branches_are_taken_by_the_stages() {
        let spec = titled("");
        for taken in ["wip", "wip/m9.1-a", "WIP/M9.1-A", "wip/m9.1-b/x", "wip/m9.1-12-b"] {
            assert!(is_taken(taken, &spec), "{taken}");
        }
        for free in ["main", "wipe", "wip/m9.1", "wip/m9.1-c", "wip/m9.1-x-a", "wip/other-a", "feat/wip"] {
            assert!(!is_taken(free, &spec), "{free}");
        }
    }

    #[test]
    fn the_branch_of_the_pr_says_what_the_plan_does() {
        for (title, branch) in [
            ("fix: the login", "fix/the-login"),
            ("feat(api): x", "feat/x"),
            ("Refactor(api)!: Split it", "refactor/split-it"),
            ("Añadir el pingüino, ¡ya!", "feat/anadir-el-pinguino-ya"),
            ("Cafe\u{301} & Straße ĐIỆN", "feat/cafe-strasse-dien"),
            ("note: not a type", "feat/note-not-a-type"),
            ("日本語", "feat/m9-1"),
            ("fix: 日本語", "fix/m9-1"),
            ("", "feat/m9-1"),
        ] {
            assert_eq!(pr_branch(&titled(title)), branch, "{title}");
        }
    }

    #[test]
    fn long_titles_are_cut_at_a_word() {
        let title = "one two three four five six seven eight nine ten eleven twelve";
        assert_eq!(pr_branch(&titled(title)), "feat/one-two-three-four-five-six-seven-eight-nine-ten");
        assert_eq!(pr_branch(&titled(&"x".repeat(80))), format!("feat/{}", "x".repeat(50)));
    }

    #[test]
    fn the_type_is_the_most_common_one_of_the_commits() {
        let mut spec = spec(
            "name: x\ntitle: the login\nstages:\n- {id: a, prompt: p, commit: {message: 'docs: a'}}\n\
             - {id: b, prompt: p, commit: {messages: {api: 'fix(x): a', web: 'fix: b'}}}\n\
             - {id: c, prompt: p, commit: {message: 'whatever'}}\n",
        );
        assert_eq!(pr_branch(&spec), "fix/the-login");
        spec.stages[1].commit.messages.remove("web");
        assert_eq!(pr_branch(&spec), "docs/the-login");
        spec.title = "ci: faster".into();
        assert_eq!(pr_branch(&spec), "ci/faster");
    }

    #[test]
    fn what_the_plan_says_about_the_pr_wins() {
        let mut spec = titled("The login");
        assert_eq!(pr_title(&spec), "The login");
        spec.merge.pr_title = Some("fix: sign in".into());
        spec.merge.branch = Some("own/branch".into());
        assert_eq!((pr_title(&spec).as_str(), pr_branch(&spec).as_str()), ("fix: sign in", "own/branch"));
        spec.title.clear();
        spec.merge.branch = None;
        assert_eq!(pr_branch(&spec), "fix/sign-in");
        spec.merge.pr_title = None;
        assert_eq!(pr_title(&spec), "m9.1");
    }

    /// The end of TestEngineHeadlessPlan of the Go version: a second plan with
    /// the same name.
    #[test]
    fn plans_with_the_same_name_have_a_number() {
        assert_eq!(ids("m9").take(3).collect::<Vec<_>>(), ["m9", "m9-2", "m9-3"]);
    }
}

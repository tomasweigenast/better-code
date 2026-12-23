//! What agents ask the user with `bcode ask`.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write;

use serde::{Deserialize, Serialize};

use crate::{AgentId, Millis, ProjectId, SessionId};

/// Shown as `q12`.
pub type QuestionId = i64;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Question {
    pub id: QuestionId,
    pub project: ProjectId,
    /// Who asks: a session, an agent, or an agent that a session started.
    pub session: Option<SessionId>,
    pub agent: Option<AgentId>,
    /// Markdown.
    pub text: String,
    /// None for a question that is answered with text.
    pub choices: Option<Choices>,
    pub asked_at: Millis,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Choices {
    pub options: Vec<String>,
    /// The option that the agent would choose.
    pub recommended: usize,
    /// Whether more than one can be chosen.
    pub many: bool,
}

/// What the user answers. Options are given by their position.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Answer {
    pub selected: Vec<usize>,
    /// An option that was not offered.
    pub other: String,
    /// Remarks about options.
    pub notes: BTreeMap<usize, String>,
    /// The answer to a question without options, or a comment.
    pub text: String,
}

impl Answer {
    pub fn text(text: impl Into<String>) -> Self {
        Self { text: text.into(), ..Self::default() }
    }

    pub fn option(option: usize) -> Self {
        Self { selected: vec![option], ..Self::default() }
    }
}

/// Whether a question can be asked. The error is for the agent.
pub fn check_question(text: &str, choices: Option<&Choices>) -> Result<(), String> {
    if text.trim().is_empty() {
        return Err("the question is empty".into());
    }
    let Some(choices) = choices else { return Ok(()) };
    if choices.options.len() < 2 {
        return Err("a question with options needs at least two of them".into());
    }
    if choices.options.iter().any(|option| option.trim().is_empty()) {
        return Err("an option is empty".into());
    }
    if choices.recommended >= choices.options.len() {
        return Err("say which option you recommend, with --recommended".into());
    }
    Ok(())
}

/// The text that the agent gets, or why it is not an answer to this question.
pub fn render_answer(choices: Option<&Choices>, answer: &Answer) -> Result<String, String> {
    let (other, text) = (answer.other.trim(), answer.text.trim());
    let Some(choices) = choices else {
        return if text.is_empty() { Err("Write an answer".into()) } else { Ok(text.to_owned()) };
    };
    let selected: BTreeSet<usize> = answer.selected.iter().copied().collect();
    if let Some(wrong) = selected.iter().find(|i| **i >= choices.options.len()) {
        return Err(format!("There is no option {}", wrong + 1));
    }
    let count = selected.len() + usize::from(!other.is_empty());
    if count == 0 {
        return Err("Choose an option or write another one".into());
    }
    if count > 1 && !choices.many {
        return Err("Only one option can be chosen".into());
    }
    let mut lines = vec![];
    for i in &selected {
        let recommended = if *i == choices.recommended { " (the recommended one)" } else { "" };
        lines.push(format!("{}{recommended}", choices.options[*i]));
    }
    if !other.is_empty() {
        lines.push(format!("{other} (not one of the options)"));
    }
    let mut out = if choices.many {
        lines.iter().fold("Answers:".to_owned(), |all, line| all + "\n- " + line)
    } else {
        format!("Answer: {}", lines[0])
    };
    for (i, note) in &answer.notes {
        let note = note.trim();
        if let Some(option) = choices.options.get(*i).filter(|_| !note.is_empty()) {
            let _ = write!(out, "\nAbout \"{option}\": {note}");
        }
    }
    if !text.is_empty() {
        let _ = write!(out, "\nComment: {text}");
    }
    Ok(out)
}

/// Reads an answer typed as text: `2` or `1,3` choose options, anything else
/// is another option.
pub fn parse_answer(choices: Option<&Choices>, text: &str) -> Answer {
    let text = text.trim();
    let Some(choices) = choices else { return Answer::text(text) };
    let numbers = text.split([',', ' ']).filter(|word| !word.is_empty()).map(|word| {
        word.parse::<usize>().ok().filter(|n| (1..=choices.options.len()).contains(n)).map(|n| n - 1)
    });
    match numbers.collect::<Option<Vec<_>>>() {
        Some(selected) if !selected.is_empty() => Answer { selected, ..Answer::default() },
        _ => Answer { other: text.into(), ..Answer::default() },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn choices(many: bool) -> Choices {
        Choices { options: vec!["Red".into(), "Green".into(), "Blue".into()], recommended: 1, many }
    }

    #[test]
    fn wrong_questions() {
        let check = |text: &str, options: &[&str], recommended| {
            let options = options.iter().map(|o| o.to_string()).collect();
            check_question(text, Some(&Choices { options, recommended, many: false }))
        };
        assert_eq!(check("Which?", &["a", "b"], 1), Ok(()));
        assert_eq!(check_question("Why?", None), Ok(()));
        assert!(check_question(" \n", None).unwrap_err().contains("empty"));
        assert!(check("Which?", &["a"], 0).unwrap_err().contains("at least two"));
        assert!(check("Which?", &["a", " "], 0).unwrap_err().contains("option is empty"));
        assert!(check("Which?", &["a", "b"], 2).unwrap_err().contains("--recommended"));
    }

    #[test]
    fn answers_as_the_agent_reads_them() {
        let (one, many) = (choices(false), choices(true));
        assert_eq!(render_answer(None, &Answer::text(" Because \n")).unwrap(), "Because");
        assert_eq!(render_answer(Some(&one), &Answer::option(0)).unwrap(), "Answer: Red");
        let recommended = render_answer(Some(&one), &Answer::option(1)).unwrap();
        assert_eq!(recommended, "Answer: Green (the recommended one)");
        let other = Answer { other: "Pink".into(), ..Answer::default() };
        assert_eq!(render_answer(Some(&one), &other).unwrap(), "Answer: Pink (not one of the options)");
        let all = Answer {
            selected: vec![2, 0, 2],
            other: "Pink".into(),
            notes: [(2, " dark ".into()), (1, " ".into()), (9, "x".into())].into(),
            text: "Thanks".into(),
        };
        assert_eq!(
            render_answer(Some(&many), &all).unwrap(),
            "Answers:\n- Red\n- Blue\n- Pink (not one of the options)\nAbout \"Blue\": dark\nComment: Thanks"
        );
    }

    #[test]
    fn wrong_answers() {
        let one = choices(false);
        assert!(render_answer(None, &Answer::default()).is_err());
        assert!(render_answer(Some(&one), &Answer::text("just a comment")).is_err());
        assert!(render_answer(Some(&one), &Answer::option(3)).unwrap_err().contains("no option 4"));
        let two = Answer { selected: vec![0], other: "Pink".into(), ..Answer::default() };
        assert!(render_answer(Some(&one), &two).unwrap_err().contains("Only one"));
        assert!(render_answer(Some(&choices(true)), &two).is_ok());
    }

    #[test]
    fn typed_answers() {
        let choices = choices(true);
        let parse = |text| parse_answer(Some(&choices), text);
        assert_eq!(parse(" 2 "), Answer::option(1));
        assert_eq!(parse("1, 3").selected, [0, 2]);
        for text in ["4", "0", "2 of them", "1,x", ""] {
            assert_eq!(parse(text), Answer { other: text.into(), ..Answer::default() }, "{text}");
        }
        assert_eq!(parse_answer(None, "2"), Answer::text("2"));
    }
}

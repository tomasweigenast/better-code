//! What agents ask the user, and what the user answers.

use std::process::ExitCode;
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use bc_client::{Client, Refused};
use bc_proto::{Choices, Question, QuestionId, Reply, Request, Snapshot, check_question, now, parse_answer};

use crate::args;
use crate::input::{origin, piped, text};
use crate::output::{Cell, NOT_YET, Style, age, print, print_json, print_text, print_whole_table, say};
use crate::projects::snapshot;

pub fn ask(args: args::Ask) -> Result<ExitCode> {
    if let Some(question) = args.wait {
        return wait(Client::connect_or_start()?, question, args.timeout);
    }
    let choices = choices(args.options, args.recommended.as_deref(), args.single || args.multi, args.multi)?;
    let text = match &args.text[..] {
        [] => piped()?.context("what is the question? Give it as an argument or in the standard input")?,
        words => text(words)?,
    };
    let text = text.trim().to_owned();
    check_question(&text, choices.as_ref()).map_err(anyhow::Error::msg)?;
    let risks = risks(&args.risks)?;
    let origin = origin(args.project)?;
    let mut client = Client::connect_or_start()?;
    let Reply::Question(question) = client.request(&Request::Ask { origin, text, choices, risks })? else {
        bail!("unexpected reply")
    };
    say(&format!("question q{} asked; waiting for the user", question.id));
    wait(client, question.id, args.timeout)
}

/// The risks that a question is about: None if `--risk` was not given, none
/// of them for `none`.
fn risks(given: &[String]) -> Result<Option<Vec<String>>> {
    let (none, ids): (Vec<_>, Vec<_>) = given.iter().partition(|id| id.trim().eq_ignore_ascii_case("none"));
    match (none.is_empty(), ids.is_empty()) {
        (true, true) => Ok(None),
        (false, true) if given.len() == 1 => Ok(Some(vec![])),
        (false, _) => bail!("--risk none can't be used with a risk id"),
        (true, false) => Ok(Some(ids.into_iter().map(|id| id.trim().to_owned()).collect())),
    }
}

/// The options of a question, if it has them or was meant to.
fn choices(
    options: Vec<String>,
    recommended: Option<&str>,
    wanted: bool,
    many: bool,
) -> Result<Option<Choices>> {
    if options.is_empty() && recommended.is_none() && !wanted {
        return Ok(None);
    }
    let recommended = match recommended.map(str::trim) {
        // None of them: checked with the rest of the question.
        None => usize::MAX,
        Some(wanted) => {
            let by_text = options.iter().position(|option| option.trim() == wanted);
            let by_number =
                || wanted.parse::<usize>().ok().filter(|n| (1..=options.len()).contains(n)).map(|n| n - 1);
            by_text.or_else(by_number).with_context(|| {
                format!("--recommended \"{wanted}\" is not an option; give its number, from 1, or its text")
            })?
        }
    };
    Ok(Some(Choices { options, recommended, many }))
}

fn wait(mut client: Client, question: QuestionId, timeout: Duration) -> Result<ExitCode> {
    let until = Instant::now() + timeout;
    loop {
        let millis = until.saturating_duration_since(Instant::now()).as_millis() as u64;
        match client.request(&Request::WaitAnswer { question, millis }) {
            Ok(Reply::Answer(Some(answer))) => {
                print_text(&answer)?;
                return Ok(ExitCode::SUCCESS);
            }
            Ok(Reply::Answer(None)) => {}
            Ok(_) => bail!("unexpected reply"),
            Err(e) if e.downcast_ref::<Refused>().is_some_and(|e| !e.stopping()) => return Err(e),
            Err(_) => {
                say("lost the connection to the core; waiting for it to be back");
                match Client::reconnect(until)? {
                    Some(back) => client = back,
                    None => break,
                }
                say("connected again; waiting for the user");
                continue;
            }
        }
        if Instant::now() >= until {
            break;
        }
        // It gave up early: not again at once.
        thread::sleep(Duration::from_millis(20));
    }
    print(&format!("No answer yet. Don't ask again; go on waiting with: bcode ask --wait q{question}\n"))?;
    Ok(ExitCode::from(NOT_YET))
}

pub fn answer(question: QuestionId, words: &[String]) -> Result<()> {
    let text = text(words)?;
    let mut client = Client::connect_or_start()?;
    let snapshot = snapshot(&mut client)?;
    let choices = find(&snapshot, question)?.choices.as_ref();
    client.request(&Request::Answer { question, answer: parse_answer(choices, &text) })?;
    Ok(())
}

pub fn dismiss(question: QuestionId) -> Result<()> {
    let mut client = Client::connect_or_start()?;
    find(&snapshot(&mut client)?, question)?;
    client.request(&Request::DismissQuestion { question })?;
    Ok(())
}

fn find(snapshot: &Snapshot, id: QuestionId) -> Result<&Question> {
    snapshot
        .question(id)
        .with_context(|| format!("no question q{id} waits for an answer; see `bcode questions`"))
}

pub fn questions(json: bool) -> Result<()> {
    let snapshot = snapshot(&mut Client::connect_or_start()?)?;
    if json {
        return print_json(&snapshot.questions);
    }
    if snapshot.questions.is_empty() {
        return print("no questions\n");
    }
    let rows = snapshot.questions.iter().flat_map(|q| rows(&snapshot, q)).collect();
    print_whole_table(["ID", "PROJECT", "FROM", "AGE", "QUESTION"], rows)
}

/// A row for each line of the question and for each option.
fn rows(snapshot: &Snapshot, question: &Question) -> Vec<[Cell; 5]> {
    let mut lines: Vec<String> = question.text.trim().lines().map(Into::into).collect();
    if let Some(choices) = &question.choices {
        for (i, option) in choices.options.iter().enumerate() {
            let recommended = if i == choices.recommended { " (recommended)" } else { "" };
            lines.push(format!("  {}. {option}{recommended}", i + 1));
        }
        if choices.many {
            lines.push("  (several can be chosen)".into());
        }
    }
    let agent = question.agent.as_ref().map(|id| match snapshot.agent(id) {
        Some(agent) => format!("{} {id}", agent.role),
        None => id.clone(),
    });
    let session = || {
        let id = question.session.as_ref()?;
        Some(snapshot.session(id).map_or(id.clone(), |s| s.label().to_owned()))
    };
    let mut head = Some([
        Cell::new(format!("q{}", question.id), Style::Attention),
        snapshot.project(question.project).map_or("", |p| &*p.name).into(),
        agent.or_else(session).unwrap_or_default().into(),
        age(now() - question.asked_at).into(),
    ]);
    let row = |line: String| {
        let [id, project, from, age] = head.take().unwrap_or_else(|| [(); 4].map(|()| "".into()));
        [id, project, from, age, line.into()]
    };
    lines.into_iter().map(row).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_options() {
        let parse = |options: &[&str], recommended| {
            let options = options.iter().map(|o| o.to_string()).collect();
            choices(options, recommended, false, false).map(|c| c.map(|c| c.recommended))
        };
        assert_eq!(parse(&[], None).unwrap(), None);
        assert_eq!(parse(&["Red", "Blue"], Some("2")).unwrap(), Some(1));
        assert_eq!(parse(&["Red", "Blue"], Some(" Red ")).unwrap(), Some(0));
        assert_eq!(parse(&["3", "1"], Some("1")).unwrap(), Some(1), "a text wins over a number");
        for wrong in ["0", "3", "red", ""] {
            assert!(parse(&["Red", "Blue"], Some(wrong)).unwrap_err().to_string().contains("not an option"));
        }
        // Found by the check of the whole question.
        let missing = choices(vec!["a".into(), "b".into()], None, false, true).unwrap().unwrap();
        assert!(missing.many);
        assert!(check_question("x", Some(&missing)).unwrap_err().contains("--recommended"));
    }
}

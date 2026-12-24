//! `bcode diff`: what changed, in pieces that an agent can read.

use std::io::{self, IsTerminal};

use anyhow::{Result, bail, ensure};
use bc_client::call;
use bc_domain::diff::{is_generated, parts};
use bc_proto::{Before, ChangedFile, Reply, RepoChanges, Request};

use crate::input::{origin, word};
use crate::output::{print, print_text};
use crate::workflow::report::file_line;

pub fn run(files: Vec<String>, part: Option<usize>) -> Result<()> {
    let text = if files.is_empty() { list(part.unwrap_or(1))? } else { changes(&files, part)? };
    if io::stdout().is_terminal() { print_text(&text) } else { print(&text) }
}

fn list(part: usize) -> Result<String> {
    let Reply::Changes { many, repos, problem } = call(&Request::Changes { origin: origin(None)? })? else {
        bail!("unexpected reply")
    };
    let mut parts = parts(&index(many, &repos, problem.as_deref()));
    let count = parts.len();
    let s = if count == 1 { "" } else { "s" };
    ensure!((1..=count).contains(&part), "the list has {count} part{s}");
    let mut text = parts.swap_remove(part - 1);
    if part < count {
        text.push_str(&format!("\nThe list goes on: `bcode diff --part {}`\n", part + 1));
    }
    Ok(text)
}

fn index(many: bool, repos: &[RepoChanges], problem: Option<&str>) -> String {
    let line = |repo: &RepoChanges, file: &ChangedFile| {
        let mut file = ChangedFile { before: Before::No, ..file.clone() };
        let generated = if is_generated(&file.path) { "  (generated)" } else { "" };
        let folder = if many { format!("{}/", repo.name) } else { String::new() };
        file.path = format!("{folder}{}{generated}", file.path);
        file_line(&file)
    };
    let (mut new, mut old) = (vec![], vec![]);
    for repo in repos {
        for file in &repo.files {
            let list = if file.before == Before::Yes { &mut old } else { &mut new };
            list.push(line(repo, file));
        }
    }
    let more: usize = repos.iter().map(|repo| repo.more_files).sum();
    let mut out = match new.len() + more {
        0 => "nothing changed\n".to_owned(),
        n => format!(
            "{n} file{} changed. See their changes with `bcode diff <file>...`, several at once if they are short.\n",
            if n == 1 { "" } else { "s" }
        ),
    };
    out.push_str(&new.concat());
    if more > 0 {
        out.push_str(&format!("  and {more} more\n"));
    }
    if !old.is_empty() {
        out.push_str(&format!("\nFrom before the task, not part of it:\n{}", old.concat()));
    }
    for repo in repos.iter().filter(|repo| !repo.made.is_empty()) {
        out.push_str(&format!("\nAlready committed in {} since the task started:\n", repo.name));
        repo.made.iter().for_each(|title| out.push_str(&format!("  {title}\n")));
    }
    if let Some(problem) = problem {
        out.push_str(&format!("\nCould not look at everything: {problem}\n"));
    }
    out
}

fn changes(files: &[String], part: Option<usize>) -> Result<String> {
    let request = Request::ReadChanges { origin: origin(None)?, files: files.to_vec(), part };
    let Reply::Diff(shown) = call(&request)? else { bail!("unexpected reply") };
    let texts: Vec<_> = shown
        .iter()
        .map(|part| {
            let of = if part.parts > 1 {
                format!(", part {} of {}", part.part, part.parts)
            } else {
                String::new()
            };
            format!("# {}{of}\n{}", part.file, part.text)
        })
        .collect();
    let goes_on = shown.iter().filter(|part| part.part < part.parts);
    let mut rest: Vec<_> = goes_on
        .map(|part| format!("It goes on: `bcode diff {} --part {}`\n", word(&part.file), part.part + 1))
        .collect();
    let missing: Vec<_> = files.iter().skip(shown.len()).map(|file| word(file)).collect();
    if !missing.is_empty() {
        rest.push(format!("These did not fit: `bcode diff {}`\n", missing.join(" ")));
    }
    let rest = if rest.is_empty() { String::new() } else { format!("\n{}", rest.concat()) };
    Ok(format!("{}{rest}", texts.join("\n")))
}

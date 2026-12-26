//! `bcode memory`: what each project remembers.

use std::io::{self, IsTerminal};
use std::process::ExitCode;
use std::time::Duration;

use anyhow::{Context, Result, bail, ensure};
use bc_client::{Client, call};
use bc_proto::{
    AgentChoice, FolderId, Found, KEYWORDS_BATCH, Memory, MemoryAction, MemoryDraft, MemoryEdit, MemoryEvent,
    MemoryKind, MemorySource, Proposal, Proposed, Reply, Request, SearchMethod, now,
};
use serde_json::json;

use crate::args::{self, Draft, DraftChange, MemoryCommand};
use crate::input::{origin, piped, text};
use crate::output::{
    Cell, Style, age, confirm, print, print_json, print_table, print_text, print_whole_table, say,
};
use crate::projects::{current, snapshot};
use crate::{agents, settings};

/// How much of each memory a search prints.
const SHOWN: usize = 600;
/// How long a scan is followed. It goes on, and there is a way to go on waiting.
const WAIT: Duration = Duration::from_secs(9 * 60);

pub fn run(args: args::Memory) -> Result<ExitCode> {
    let ask = |action| request(args.project.clone(), action);
    match args.command {
        MemoryCommand::Status { json } => status(args.project, json)?,
        MemoryCommand::Enable { no_extract, no_model_search, backend, model } => {
            let mut memory =
                json!({"enabled": true, "extract": !no_extract, "model_search": !no_model_search});
            for (name, value) in [("backend", backend), ("model", model)] {
                if let Some(value) = value {
                    memory[name] = value.into();
                }
            }
            let memory = settings::change(json!({ "memory": memory }))?.memory;
            say(&format!("the memory is on, with {} {}", memory.backend, memory.model));
        }
        MemoryCommand::Disable => {
            settings::change(json!({"memory": {"enabled": false}}))?;
            say("the memory is off; what is saved stays");
        }
        MemoryCommand::Search { query, kind, limit, text: text_only, json } => {
            let query = text(&query)?;
            let action = MemoryAction::Search { query, kind: kind.map(Into::into), limit, text_only };
            let Reply::Found(found) = ask(action)? else { bail!("unexpected reply") };
            if json {
                print_json(&found)?;
            } else {
                print_found(&found)?;
            }
        }
        MemoryCommand::Get { memory, history, json } => {
            let found = one(ask(MemoryAction::Get { memory })?)?;
            let history = match history {
                false => None,
                true => match ask(MemoryAction::History { memory })? {
                    Reply::Revisions(revisions) => Some(revisions),
                    _ => bail!("unexpected reply"),
                },
            };
            if json {
                let mut value = serde_json::to_value(&found)?;
                if let Some(history) = history {
                    value["history"] = serde_json::to_value(history)?;
                }
                return print_json(&value).map(|()| ExitCode::SUCCESS);
            }
            let mut whole = format!("{}\n{}\n\n{}\n", head(&found), found.draft.title, found.draft.content);
            whole += &keywords(&found.draft);
            whole += &changed_files(&found);
            for old in history
                .iter()
                .flatten()
                .filter(|old| old.replaced.is_some() || old.revision != found.revision)
            {
                let ago = age(now() - old.at);
                let of = old.replaced.map(|id| format!("m{id}, that it replaced · ")).unwrap_or_default();
                let what = format!("{of}revision {} · {} · {ago} ago", old.revision, old.author);
                whole += &format!("\n--- {what}\n{}\n\n{}\n", old.draft.title, old.draft.content);
            }
            print_text(&whole)?;
        }
        MemoryCommand::Ls { kind, stale, unused, json } => {
            let mut memories = many(ask(MemoryAction::List { kind: kind.map(Into::into) })?)?;
            memories.retain(|Memory { trust, .. }| {
                (!stale || !trust.changed_files.is_empty()) && (!unused || trust.unused)
            });
            if json {
                print_json(&memories)?;
            } else {
                list(&memories)?;
                if stale && !memories.is_empty() {
                    say(
                        "`bcode memory get m1` says which files; `bcode memory confirm m1` if it is still true",
                    );
                }
            }
        }
        MemoryCommand::Add { draft, pin } => {
            let draft = self::draft(args.project.clone(), draft)?;
            saved(one(ask(MemoryAction::Add { draft, pinned: pin })?)?)?;
        }
        MemoryCommand::Edit { memory, change } => {
            let DraftChange { kind, title, topic, folder, keywords } = change;
            let folder = match folder.as_deref() {
                None => None,
                Some("") => Some(0),
                Some(folder) => Some(folder_id(args.project.clone(), folder)?),
            };
            let named = kind.is_some()
                || title.is_some()
                || topic.is_some()
                || folder.is_some()
                || keywords.is_some();
            let content = piped()?.map(|text| text.trim().to_owned());
            ensure!(named || content.is_some(), "nothing to change: see `bcode memory edit --help`");
            let edit = MemoryEdit { kind: kind.map(Into::into), title, content, topic, folder, keywords };
            saved(one(ask(MemoryAction::Edit { memory, edit })?)?)?;
        }
        MemoryCommand::Confirm { memory } => drop(ask(MemoryAction::Confirm { memory })?),
        MemoryCommand::Rm { memory } => drop(ask(MemoryAction::Remove { memory })?),
        MemoryCommand::Pin { memory } => drop(ask(MemoryAction::Pin { memory, pinned: true })?),
        MemoryCommand::Unpin { memory } => drop(ask(MemoryAction::Pin { memory, pinned: false })?),
        MemoryCommand::Propose { draft } => {
            let draft = self::draft(args.project.clone(), draft)?;
            let Reply::Proposed(proposed) = ask(MemoryAction::Propose { draft })? else {
                bail!("unexpected reply")
            };
            match proposed {
                Proposed::New(proposal) => {
                    print(&format!("p{}\n", proposal.id))?;
                    say("proposed: the user decides whether it is saved");
                }
                // Whoever proposed it has nothing else to do.
                Proposed::Known(why) => say(&format!("not needed: {why}")),
            }
        }
        MemoryCommand::Pending { json } => {
            let Reply::Proposals(proposals) = ask(MemoryAction::Pending)? else { bail!("unexpected reply") };
            if json {
                print_json(&proposals)?;
            } else {
                pending(&proposals)?;
            }
        }
        MemoryCommand::Approve { proposals, replace, .. } => {
            let memories = many(ask(MemoryAction::Approve { proposals, replace })?)?;
            if memories.is_empty() {
                say("nothing was waiting");
            } else {
                list(&memories)?;
            }
        }
        MemoryCommand::Reject { proposals, reason, .. } => {
            ask(MemoryAction::Reject { proposals, reason: reason.unwrap_or_default() })?;
        }
        MemoryCommand::Keywords { fill, yes } => {
            let mut memories = many(ask(MemoryAction::List { kind: None })?)?;
            memories.retain(|memory| memory.draft.keywords.is_empty());
            if !fill || memories.is_empty() {
                if memories.is_empty() {
                    say("every memory has keywords");
                } else {
                    list(&memories)?;
                    say("`bcode memory keywords --fill` writes them with a model");
                }
                return Ok(ExitCode::SUCCESS);
            }
            fill_keywords(&memories, yes, ask)?;
        }
        MemoryCommand::Scan { focus, backend, model, detach } => {
            let choice = AgentChoice { backend, model, effort: None };
            let mut client = Client::connect_or_start()?;
            let action = MemoryAction::Scan { focus: focus.unwrap_or_default(), choice };
            let scan = Request::Memory { origin: origin(args.project)?, action };
            let Reply::Agent(agent) = client.request(&scan)? else { bail!("unexpected reply") };
            if detach {
                print(&format!("{}\n", agent.id))?;
                return Ok(ExitCode::SUCCESS);
            }
            say(&format!("agent {} reads the project with {}", agent.id, agents::runner(&agent)));
            return agents::wait(client, &agent.id, 0, WAIT);
        }
        MemoryCommand::Context { query } => {
            let Reply::Text(block) = ask(MemoryAction::Context { query: text(&query)? })? else {
                bail!("unexpected reply")
            };
            if !block.is_empty() {
                print_text(&block)?;
            }
        }
        MemoryCommand::Log { limit, json } => {
            let Reply::MemoryLog(events) = ask(MemoryAction::Log { limit })? else {
                bail!("unexpected reply")
            };
            if json {
                print_json(&events)?;
            } else {
                log(&events)?;
            }
        }
    }
    Ok(ExitCode::SUCCESS)
}

/// Asks a model for the keywords of these memories, and saves them. The user
/// says yes before it spends, and after seeing them.
fn fill_keywords(memories: &[Memory], yes: bool, ask: impl Fn(MemoryAction) -> Result<Reply>) -> Result<()> {
    ensure!(yes || io::stdin().is_terminal(), "pass --yes to ask a model and save what it writes");
    let model = snapshot(&mut Client::connect_or_start()?)?.settings.memory.model;
    let count = match memories.len() {
        1 => "1 memory".to_owned(),
        n => format!("{n} memories"),
    };
    if !yes && !confirm(&format!("Ask {model} for the keywords of {count}? It costs money."), false)? {
        return Ok(());
    }
    let mut found = vec![];
    for batch in memories.chunks(KEYWORDS_BATCH) {
        let ids = batch.iter().map(|memory| memory.id).collect();
        match ask(MemoryAction::SuggestKeywords { memories: ids }) {
            Ok(Reply::Keywords(keywords)) => found.extend(keywords),
            Ok(_) => bail!("unexpected reply"),
            // What was paid for is not lost.
            Err(e) if !found.is_empty() => {
                say(&format!("the rest has none: {e:#}"));
                break;
            }
            Err(e) => return Err(e),
        }
    }
    ensure!(!found.is_empty(), "the model wrote no keywords");
    let rows = found.iter().map(|one| {
        let title = memories.iter().find(|memory| memory.id == one.memory).map(|m| m.draft.title.clone());
        [format!("m{}", one.memory).into(), title.unwrap_or_default().into(), (&*one.keywords).into()]
    });
    print_whole_table(["ID", "TITLE", "KEYWORDS"], rows.collect())?;
    if !yes && !confirm("Save them?", false)? {
        return Ok(());
    }
    let saved = many(ask(MemoryAction::FillKeywords { keywords: found })?)?.len();
    say(&format!("saved in {saved} of {count}"));
    Ok(())
}

fn request(project: Option<String>, action: MemoryAction) -> Result<Reply> {
    call(&Request::Memory { origin: origin(project)?, action })
}

fn one(reply: Reply) -> Result<Memory> {
    match reply {
        Reply::Memory(memory) => Ok(*memory),
        _ => bail!("unexpected reply"),
    }
}

fn many(reply: Reply) -> Result<Vec<Memory>> {
    match reply {
        Reply::Memories(memories) => Ok(memories),
        _ => bail!("unexpected reply"),
    }
}

fn draft(project: Option<String>, draft: Draft) -> Result<MemoryDraft> {
    let content = piped()?.context("the content is missing: give it in the standard input")?;
    let folder = draft.folder.map(|folder| folder_id(project, &folder)).transpose()?;
    Ok(MemoryDraft {
        kind: draft.kind.into(),
        title: draft.title,
        content: content.trim().into(),
        topic: draft.topic,
        folder,
        keywords: draft.keywords.unwrap_or_default(),
    })
}

fn folder_id(project: Option<String>, alias: &str) -> Result<FolderId> {
    let mut client = Client::connect_or_start()?;
    let snapshot = snapshot(&mut client)?;
    let project = current(&mut client, &snapshot, project)?;
    let folder = project.folders.iter().find(|folder| folder.alias.to_lowercase() == alias.to_lowercase());
    let folder = folder.with_context(|| {
        let names: Vec<_> = project.folders.iter().map(|folder| &*folder.alias).collect();
        format!("\"{}\" has no folder \"{alias}\": it has {}", project.name, names.join(", "))
    })?;
    Ok(folder.id)
}

fn status(project: Option<String>, json: bool) -> Result<()> {
    let mut client = Client::connect_or_start()?;
    let snapshot = snapshot(&mut client)?;
    let memory = &snapshot.settings.memory;
    // The settings are of all projects: they are there also outside of one.
    let found = match project {
        Some(_) => Some(current(&mut client, &snapshot, project)?),
        None => current(&mut client, &snapshot, None).ok(),
    };
    let counts = found.as_ref().map(|p| snapshot.memory(p.id).cloned().unwrap_or_default());
    if json {
        let project = found.as_ref().map(|p| &p.name);
        let (saved, pending) = counts.as_ref().map(|c| (c.memories, c.pending)).unzip();
        return print_json(
            &json!({"settings": memory, "project": project, "memories": saved, "pending": pending}),
        );
    }
    let switch = |on| if on { "on" } else { "off" };
    let mut text = match memory.enabled {
        false => "The memory is off: `bcode memory enable` turns it on\n".to_owned(),
        true => format!(
            "The memory is on, with {} {}\nLooks for memories in the work that ends: {}\nAsks a model when a search finds little: {}\n",
            memory.backend,
            memory.model,
            switch(memory.extract),
            switch(memory.model_search)
        ),
    };
    if let (Some(project), Some(counts)) = (found, counts) {
        let waiting = match counts.pending {
            0 => String::new(),
            n => format!(", and {n} that wait for you: `bcode memory pending`"),
        };
        text += &format!("{}: {} saved{waiting}\n", project.name, counts.memories);
    }
    print_text(&text)
}

fn print_found(found: &Found) -> Result<()> {
    if let Some(note) = &found.note {
        say(&format!("no model looked at them: {note}"));
    }
    if found.memories.is_empty() {
        return print("nothing relevant\n");
    }
    let whole = found.memories.iter().map(|memory| {
        let MemoryDraft { title, content, .. } = &memory.draft;
        let cut = content.char_indices().nth(SHOWN).map(|(i, _)| i);
        let (shown, more) = match cut {
            Some(end) => (&content[..end], format!("…\n(more in `bcode memory get m{}`)", memory.id)),
            None => (&content[..], String::new()),
        };
        format!("{}\n{title}\n{shown}{more}\n{}", head(memory), changed_files(memory))
    });
    print_text(&whole.collect::<Vec<_>>().join("\n"))
}

fn head(memory: &Memory) -> String {
    let mut parts = vec![format!("m{}", memory.id), kind_name(memory.draft.kind).into()];
    parts.extend(memory.pinned.then(|| "pinned".into()));
    parts.extend(memory.draft.topic.clone());
    parts.push(memory.by.author.clone());
    parts.extend(memory.by.plan.as_ref().map(|of| match &of.stage {
        Some(stage) => format!("{}/{stage}", of.plan),
        None => of.plan.clone(),
    }));
    parts.push(format!("{} ago", age(now() - memory.updated_at)));
    parts.join(" · ")
}

/// The line of the keywords, if there are any.
fn keywords(draft: &MemoryDraft) -> String {
    match &*draft.keywords {
        "" => String::new(),
        keywords => format!("Keywords: {keywords}\n"),
    }
}

/// Why it has to be checked, if some of its files changed.
fn changed_files(memory: &Memory) -> String {
    match &*memory.trust.changed_files {
        [] => String::new(),
        files => format!("Its files changed since, check it: {}\n", files.join(", ")),
    }
}

fn saved(memory: Memory) -> Result<()> {
    print(&format!("m{}\n", memory.id))?;
    if memory.revision > 1 {
        say(&format!("it is revision {}: `bcode memory get m{} --history`", memory.revision, memory.id));
    }
    Ok(())
}

fn list(memories: &[Memory]) -> Result<()> {
    if memories.is_empty() {
        return print("no memories\n");
    }
    let rows = memories.iter().map(|memory| {
        [
            format!("m{}", memory.id).into(),
            kind_name(memory.draft.kind).into(),
            Cell::new(if memory.pinned { "pinned" } else { "" }, Style::Active),
            age(now() - memory.updated_at).into(),
            memory.draft.title.clone().into(),
        ]
    });
    print_table(["ID", "TYPE", "", "AGE", "TITLE"], rows.collect())
}

fn pending(proposals: &[Proposal]) -> Result<()> {
    if proposals.is_empty() {
        return print("no proposals\n");
    }
    let whole = proposals.iter().map(|proposal| {
        let MemoryDraft { kind, title, content, topic, .. } = &proposal.draft;
        let topic = topic.as_ref().map(|topic| format!(" · {topic}")).unwrap_or_default();
        let from = match proposal.by.source {
            MemorySource::Extraction => " · from work that ended",
            MemorySource::Scan => " · from the files",
            MemorySource::Proposal | MemorySource::User => "",
        };
        let ago = age(now() - proposal.at);
        let head = format!(
            "p{} · {}{topic} · {}{from} · {ago} ago",
            proposal.id,
            kind_name(*kind),
            proposal.by.author
        );
        let mut whole = format!("{head}\n{title}\n{content}\n{}", keywords(&proposal.draft));
        for memory in &proposal.similar {
            let is_same = proposal.draft.topic.is_some() && proposal.draft.topic == memory.draft.topic;
            let other_topic = !is_same && proposal.draft.topic.is_some() && memory.draft.topic.is_some();
            let why = match (is_same, other_topic) {
                (true, _) => "It will change the one with its topic",
                (_, true) => "Like one saved, with another topic",
                _ => "Like one saved",
            };
            whole += &format!("{why}: m{} · {}\n", memory.id, memory.draft.title);
        }
        whole
    });
    print_text(&whole.collect::<Vec<_>>().join("\n"))?;
    say("`bcode memory approve p1 p2` saves them, or --all; `bcode memory reject` discards them");
    if proposals.iter().any(|proposal| !proposal.similar.is_empty()) {
        say("`bcode memory approve p1 --replace m1` saves one in the place of a memory");
    }
    Ok(())
}

fn log(events: &[MemoryEvent]) -> Result<()> {
    if events.is_empty() {
        return print("nothing happened yet\n");
    }
    let rows = events.iter().map(|event| {
        let method = event.method.map(|method| match method {
            SearchMethod::Text => "words",
            SearchMethod::Model => "model",
            SearchMethod::Recent => "last ones",
        });
        let mut more: Vec<String> = vec![];
        more.extend(event.count.map(|count| count.to_string()));
        more.extend(method.map(Into::into));
        more.extend(event.cost.map(|cost| cost.to_string()));
        more.extend(event.millis.map(|millis| format!("{:.1}s", millis as f64 / 1e3)));
        more.extend(event.note.clone());
        [
            age(now() - event.at).into(),
            (&*event.what).into(),
            (&*event.who).into(),
            (&*event.text).into(),
            Cell::new(more.join(" · "), Style::Dim),
        ]
    });
    print_table(["AGE", "WHAT", "WHO", "TEXT", ""], rows.collect())
}

pub fn kind_name(kind: MemoryKind) -> &'static str {
    match kind {
        MemoryKind::Decision => "decision",
        MemoryKind::Convention => "convention",
        MemoryKind::Gotcha => "gotcha",
        MemoryKind::Fact => "fact",
    }
}

//! What the bot asks before it does something: a confirmation, a text or a
//! choice. Each one is about one [`Subject`], and is over when that is.

use std::path::PathBuf;

use bc_domain::approval::Draft;
use bc_domain::remote::{self, Line};
use bc_domain::waits::Wait;
use bc_proto::{Flow, Millis, ProjectId, Snapshot};
use serde::{Deserialize, Serialize};

use super::subject::Subject;
use super::{Bot, Pending, Slot, clip, data, hash_of, key_of, waits_of};
use crate::{Action, Button, Buttons, Call, Command, Effect, Look, Press, Sender, render};

/// The most that are open at once: the oldest one is forgotten.
const ASKS: usize = 40;
/// Backends to choose from.
const BACKENDS: usize = 12;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) enum Kind {
    /// With what the user wrote for the commit of each repository.
    Approve {
        messages: Vec<(PathBuf, String)>,
    },
    /// What should be different: the reply is the answer.
    Reject,
    StopAgent,
    HandOver {
        backends: Vec<String>,
    },
    Clear,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Ask {
    pub about: Subject,
    pub kind: Kind,
    pub project: ProjectId,
    /// One for each repository of an approval; else only one. The last one has
    /// the buttons.
    pub parts: Vec<Part>,
    /// What was answered, and when. It is over once the core did it.
    pub answered: Option<(String, Millis)>,
    /// How it ended: what is left is to say so.
    pub over: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Part {
    root: Option<PathBuf>,
    pub message: Option<i64>,
    /// The text without buttons, as it is now.
    html: String,
    /// Of what Telegram has.
    pub hash: u64,
}

impl Bot {
    /// Asks something. The same question that is still open is not asked again.
    pub(super) fn ask(&mut self, about: Subject, kind: Kind, snap: &Snapshot, now: Millis) {
        let same = |ask: &Ask| {
            ask.over.is_none()
                && ask.about == about
                && std::mem::discriminant(&ask.kind) == std::mem::discriminant(&kind)
        };
        if self.memory.asks.values().any(same) {
            return;
        }
        let Some(project) = project_of(&about, snap) else { return };
        let roots = match (&about, &kind) {
            (Subject::Flow { id, .. }, Kind::Approve { messages }) => {
                snap.flow(id).map(|flow| commit_roots(snap, flow, messages)).unwrap_or_default()
            }
            _ => vec![],
        };
        let mut parts: Vec<Part> =
            roots.into_iter().map(|root| Part { root: Some(root), ..Part::default() }).collect();
        if parts.is_empty() {
            parts.push(Part::default());
        }
        let id = self.new_id(now);
        self.memory.asks.insert(id, Ask { about, kind, project, parts, answered: None, over: None });
        while self.memory.asks.len() > ASKS {
            self.memory.asks.pop_first();
        }
    }

    /// Sends what is asked, keeps it up to date, and says how it ended.
    pub(super) fn asks(&mut self, snap: &Snapshot, now: Millis, out: &mut Vec<Effect>) {
        let ids: Vec<u64> = self.memory.asks.keys().copied().collect();
        for id in ids {
            let Some(ask) = self.memory.asks.get(&id).cloned() else { continue };
            let over = ask.over.clone().or_else(|| {
                let how = ask.answered.as_ref().map(|(how, _)| how.clone());
                (!ask.about.holds(snap))
                    .then(|| how.unwrap_or_else(|| ask.about.ended(snap, "No longer needed").to_owned()))
            });
            // It says how it ended once the core has answered.
            if self.busy(|slot| matches!(slot, Slot::Act(pending) if pending.ask == Some(id))) {
                continue;
            }
            // Without the last message there are no buttons to take away.
            let unseen = ask.parts.last().is_none_or(|part| part.message.is_none());
            if over.is_some() && unseen {
                self.memory.asks.remove(&id);
                continue;
            }
            let Some(thread) = self.thread(Some(ask.project)) else { continue };
            for index in 0..ask.parts.len() {
                if self.busy(|slot| matches!(slot, Slot::Ask { id: i, .. } if *i == id)) {
                    break;
                }
                self.post_part(id, index, over.as_deref(), thread, snap, now, out);
            }
            if let Some(over) = over
                && let Some(ask) = self.memory.asks.get_mut(&id)
            {
                ask.over = Some(over);
            }
        }
    }

    /// One message of an ask. The next one waits until this one arrived, so
    /// that the buttons come after all that they are about.
    #[expect(clippy::too_many_arguments, reason = "one step of the loop above")]
    fn post_part(
        &mut self,
        id: u64,
        index: usize,
        over: Option<&str>,
        thread: i64,
        snap: &Snapshot,
        now: Millis,
        out: &mut Vec<Effect>,
    ) {
        let Some(ask) = self.memory.asks.get(&id) else { return };
        let Some(part) = ask.parts.get(index).cloned() else { return };
        let last = index + 1 == ask.parts.len();
        let (html, buttons) = match over {
            // Only the last one says how it ended: the others just stay.
            Some(_) if !last => return,
            Some(how) => (render::settled(&part.html, how), vec![]),
            None => {
                let Some(html) = ask_text(ask, &part, snap) else { return };
                let buttons = if last { ask_buttons(id, ask, snap) } else { vec![] };
                (html, buttons)
            }
        };
        let hash = hash_of(&html, &buttons);
        let slot = Slot::Ask { id, part: index, project: ask.project, hash, over: over.is_some() };
        let call = match part.message {
            None if over.is_some() => return,
            None => {
                Call::Send { topic: Some(thread), reply_to: None, html: html.clone(), buttons, silent: true }
            }
            Some(_) if part.hash == hash => return,
            Some(message) => {
                if over.is_none() && !self.throttled_edit(&format!("ask-{id}-{index}"), now) {
                    return;
                }
                Call::Edit { message, html: html.clone(), buttons }
            }
        };
        if over.is_none()
            && let Some(part) = self.memory.asks.get_mut(&id).and_then(|ask| ask.parts.get_mut(index))
        {
            part.html = html;
        }
        self.call(out, call, slot);
    }

    /// A button of something that the bot asked.
    #[expect(clippy::too_many_arguments, reason = "what every button needs")]
    pub(super) fn answer_ask(
        &mut self,
        from: &Sender,
        query: String,
        id: u64,
        choice: data::Choice,
        snap: &Snapshot,
        now: Millis,
        out: &mut Vec<Effect>,
    ) {
        let Some(ask) = self.memory.asks.get(&id).filter(|ask| ask.over.is_none()).cloned() else {
            return self.alert(out, query, "No longer needed");
        };
        if !ask.about.holds(snap) {
            return self.alert(out, query, "No longer needed");
        }
        if self.is_answered(id, now) {
            return self.alert(out, query, "Already answered");
        }
        if choice == data::Choice::No {
            if let Some(ask) = self.memory.asks.get_mut(&id) {
                ask.over = Some("Cancelled".to_owned());
            }
            return self.ack(out, query);
        }
        // What it says is changing: the user decides once they can see it.
        if self.busy(|slot| matches!(slot, Slot::Ask { id: i, .. } if *i == id)) {
            return self.alert(out, query, "It is being updated: look at it and press again");
        }
        let (action, how) = match (&ask.kind, &ask.about, choice) {
            (Kind::Approve { messages }, Subject::Flow { id: flow, revision }, data::Choice::Yes) => {
                let Some(shown) = snap.flow(flow) else { return self.alert(out, query, "No longer needed") };
                let draft = draft(shown, messages);
                let commits = if commits(snap, shown) { draft.commits(shown) } else { vec![] };
                if commits.iter().any(|commit| commit.message.trim().is_empty()) {
                    return self.alert(out, query, "Write the commit message first: reply to it");
                }
                if !commits.iter().all(|commit| render::shows_whole(&commit.message)) {
                    let why =
                        "A commit message is too long to show here: reply with a shorter one, or use the app";
                    return self.alert(out, query, why);
                }
                let action = Action::Approve { flow: flow.clone(), revision: *revision, commits };
                (action, "Approved here".to_owned())
            }
            (Kind::StopAgent, Subject::Agent { id: agent, stalled_at }, data::Choice::Yes) => {
                let action = Action::StopAgent { agent: agent.clone(), stalled_at: *stalled_at };
                (action, "Stopped here".to_owned())
            }
            (
                Kind::HandOver { backends },
                Subject::Agent { id: agent, stalled_at },
                data::Choice::Pick(index),
            ) => {
                let Some(backend) = backends.get(index).cloned() else {
                    return self.alert(out, query, "Out of date");
                };
                let how = format!("Handed over to {backend}");
                (Action::SwitchAgent { agent: agent.clone(), stalled_at: *stalled_at, backend }, how)
            }
            (Kind::Clear, Subject::Conversation { session, id: conversation }, data::Choice::Yes) => {
                let action = Action::Command {
                    session: session.clone(),
                    conversation: conversation.clone(),
                    command: Command::Clear,
                };
                (action, "Cleared here".to_owned())
            }
            _ => return self.alert(out, query, "Out of date"),
        };
        self.ack(out, query);
        self.settle_ask(from, id, &how, action, snap, now, out);
    }

    /// Asks the core for the answer of an ask, which is taken once.
    #[expect(clippy::too_many_arguments, reason = "what every answer needs")]
    fn settle_ask(
        &mut self,
        from: &Sender,
        id: u64,
        how: &str,
        action: Action,
        snap: &Snapshot,
        now: Millis,
        out: &mut Vec<Effect>,
    ) {
        let Some(ask) = self.memory.asks.get_mut(&id) else { return };
        ask.answered = Some((how.to_owned(), now));
        let (about, project) = (ask.about.clone(), ask.project);
        let card = card_of(&about, snap);
        if let Some(card) = card.as_ref().and_then(|key| self.memory.cards.get_mut(key)) {
            card.answered = Some((how.to_owned(), now));
        }
        let pending =
            Pending { thread: self.thread(Some(project)), card, ask: Some(id), ..Pending::default() };
        self.emit_act(from, action, pending, now, out);
    }

    fn is_answered(&self, id: u64, now: Millis) -> bool {
        if self.busy(|slot| matches!(slot, Slot::Act(pending) if pending.ask == Some(id))) {
            return true;
        }
        let answered = self.memory.asks.get(&id).and_then(|ask| ask.answered.as_ref());
        answered.is_some_and(|(_, at)| now - at < super::ANSWER_HOLD)
    }

    /// A reply to what the bot asked. `Err` is for the user; `Ok` is what the
    /// core has to do, if there is something.
    pub(super) fn reply_to_ask(
        &mut self,
        id: u64,
        part: usize,
        text: &str,
        snap: &Snapshot,
        now: Millis,
    ) -> Result<Option<(Action, Pending)>, String> {
        let over = || "That is over.".to_owned();
        let ask = self.memory.asks.get(&id).filter(|ask| ask.over.is_none() && ask.about.holds(snap));
        let ask = ask.cloned().ok_or_else(over)?;
        if self.is_answered(id, now) {
            return Err("It was already answered.".to_owned());
        }
        if remote::read(text) == Line::Empty {
            return Err("That is empty: write it in a reply.".to_owned());
        }
        let text = text.trim();
        match (&ask.kind, &ask.about) {
            (Kind::Approve { .. }, _) => {
                let root = ask.parts.get(part).and_then(|part| part.root.clone());
                let Some(root) = root else { return Err("There is no message to change.".to_owned()) };
                if let Some(Ask { kind: Kind::Approve { messages }, .. }) = self.memory.asks.get_mut(&id) {
                    messages.retain(|(other, _)| *other != root);
                    messages.push((root, text.to_owned()));
                }
                // It is shown at once: the user is looking at it.
                self.edited.remove(&format!("ask-{id}-{part}"));
                Ok(None)
            }
            (Kind::Reject, Subject::Flow { id: flow, revision }) => {
                let action =
                    Action::Reject { flow: flow.clone(), revision: *revision, feedback: text.to_owned() };
                let pending = Pending {
                    thread: self.thread(Some(ask.project)),
                    card: card_of(&ask.about, snap),
                    ask: Some(id),
                    how: Some("Sent back here"),
                    ..Pending::default()
                };
                Ok(Some((action, pending)))
            }
            _ => Err("Use the buttons of that message.".to_owned()),
        }
    }

    /// Marks what a pending action answers, when it is about to be done.
    pub(super) fn mark_answered(&mut self, pending: &Pending, how: &str, now: Millis) {
        if let Some(ask) = pending.ask.and_then(|id| self.memory.asks.get_mut(&id)) {
            ask.answered = Some((how.to_owned(), now));
        }
        if let Some(card) = pending.card.as_ref().and_then(|key| self.memory.cards.get_mut(key)) {
            card.answered = Some((how.to_owned(), now));
        }
    }

    /// The backends came: the user chooses one, other than the one that stalled.
    pub(super) fn ask_backend(&mut self, about: Subject, names: Vec<String>, snap: &Snapshot, now: Millis) {
        let Subject::Agent { id, .. } = &about else { return };
        let current = snap.agent(id).map(|agent| agent.backend.clone());
        let mut backends: Vec<String> =
            names.into_iter().filter(|name| Some(name) != current.as_ref()).collect();
        backends.truncate(BACKENDS);
        if about.holds(snap) {
            self.ask(about, Kind::HandOver { backends }, snap, now);
        }
    }
}

/// The key of the card of a subject, if it is still there.
pub(super) fn card_of(about: &Subject, snap: &Snapshot) -> Option<String> {
    waits_of(snap).iter().find(|wait| Subject::of(wait).as_ref() == Some(about)).map(key_of)
}

fn project_of(about: &Subject, snap: &Snapshot) -> Option<ProjectId> {
    match about {
        Subject::Flow { id, .. } => snap.flow(id).map(|flow| flow.project),
        Subject::Plan { id, .. } => snap.plan(id).map(|plan| plan.project),
        Subject::Agent { id, .. } => snap.agent(id).map(|agent| agent.project),
        Subject::Conversation { session, .. } => snap.session(session).map(|session| session.project),
    }
}

/// Whether the project of a flow commits at all.
fn commits(snap: &Snapshot, flow: &Flow) -> bool {
    snap.project(flow.project).is_some_and(|project| project.config.commit)
}

/// What the user decided about an approval: the same as the app does with it.
fn draft(flow: &Flow, messages: &[(PathBuf, String)]) -> Draft {
    let mut draft = Draft::default();
    draft.update(flow);
    for (root, message) in messages {
        draft.set_message(root, message.clone());
    }
    draft
}

fn commit_roots(snap: &Snapshot, flow: &Flow, messages: &[(PathBuf, String)]) -> Vec<PathBuf> {
    if !commits(snap, flow) {
        return vec![];
    }
    draft(flow, messages).commits(flow).into_iter().map(|commit| commit.root).collect()
}

fn ask_text(ask: &Ask, part: &Part, snap: &Snapshot) -> Option<String> {
    let title = || {
        let waits = waits_of(snap);
        let wait = waits.iter().find(|wait| Subject::of(wait).as_ref() == Some(&ask.about))?;
        Some(Wait::title(wait, snap))
    };
    Some(match (&ask.kind, &ask.about) {
        (Kind::Approve { messages }, Subject::Flow { id, .. }) => {
            let flow = snap.flow(id)?;
            let Some(root) = &part.root else {
                return Some(render::approve(&title()?, commits(snap, flow)));
            };
            let repo = flow.repos.iter().find(|repo| repo.root == *root)?;
            let commits = draft(flow, messages).commits(flow);
            let commit = commits.iter().find(|commit| commit.root == *root)?;
            render::commit(repo, commit)
        }
        (Kind::Reject, _) => render::notice(&format!(
            "**{}**\nWhat should be different? Reply to this message: it goes back with what you write.",
            title()?.replace(['*', '`'], "'")
        )),
        (Kind::StopAgent, _) => render::notice(&format!(
            "Stop **{}**? Its work ends here, and what it already changed stays.",
            title()?.replace(['*', '`'], "'")
        )),
        (Kind::HandOver { backends }, _) => {
            let who = title()?.replace(['*', '`'], "'");
            render::notice(&if backends.is_empty() {
                format!("No other agents are set up to go on with **{who}**. Add one in the app.")
            } else {
                format!("Who goes on with **{who}**?")
            })
        }
        (Kind::Clear, Subject::Conversation { session, .. }) => {
            let who = render::label(snap.session(session)?).replace(['*', '`'], "'");
            render::notice(&format!(
                "Clear the conversation of **{who}**? Claude forgets all of it and starts a new one. \
                 Your files are not touched."
            ))
        }
        _ => return None,
    })
}

fn ask_buttons(id: u64, ask: &Ask, snap: &Snapshot) -> Buttons {
    let button = |text: &str, choice, look| {
        vec![Button { text: text.to_owned(), does: Press::Data(data::ask(id, choice)), look }]
    };
    let cancel = || button("Cancel", data::Choice::No, Look::Plain);
    let yes = |text: &str, look| vec![button(text, data::Choice::Yes, look), cancel()];
    match (&ask.kind, &ask.about) {
        (Kind::Approve { messages }, Subject::Flow { id: flow, .. }) => {
            let label = snap.flow(flow).map(|flow| draft(flow, messages).action(flow, commits(snap, flow)));
            yes(&clip(&label.unwrap_or_else(|| "Approve".to_owned()), 60), Look::Good)
        }
        (Kind::StopAgent, _) => yes("Stop it", Look::Bad),
        (Kind::Clear, _) => yes("Clear it", Look::Bad),
        (Kind::HandOver { backends }, _) => {
            let pick =
                |(i, name): (usize, &String)| button(&clip(name, 40), data::Choice::Pick(i), Look::Plain);
            backends.iter().enumerate().map(pick).chain([cancel()]).collect()
        }
        _ => vec![cancel()],
    }
}

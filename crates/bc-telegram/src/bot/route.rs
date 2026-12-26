//! What the user writes and presses. Each path that asks the core for
//! something goes through `emit_act`, which checks the user first.

use bc_domain::waits::plan::broken;
use bc_domain::waits::{self, State, Wait};
use bc_proto::{Answer, ChecksDecision, Millis, PlanStatus, ProjectId, Question, SessionId, Snapshot, Stage};

use super::asks::{Kind, card_of};
use super::cards::answered_text;
use super::data::Verb;
use super::subject::Subject;
use super::{
    Bot, Pending, Route, STALE_AFTER, STALE_KEEP, ScreenTo, Slot, Stale, clip, commands, data, key_of,
    waits_of,
};
use crate::{Action, Button, Call, Command, Effect, Look, Press, Sender, render};

/// A text or other message from the user.
pub(super) struct Message {
    pub id: i64,
    pub topic: Option<i64>,
    pub reply_to: Option<i64>,
    pub at: Millis,
    pub text: Option<String>,
}

/// A button that the user pressed.
pub(super) struct Pressed<'a> {
    pub query: String,
    pub message: Option<i64>,
    pub data: &'a str,
}

/// What a text of the user means.
enum Resolved {
    /// Said back to the user, and nothing is done.
    Explain(String),
    Act(Action),
    /// A command for a session.
    Command(SessionId, Command),
}

impl Bot {
    pub(super) fn message(
        &mut self,
        from: &Sender,
        message: Message,
        snap: &Snapshot,
        now: Millis,
        out: &mut Vec<Effect>,
    ) {
        let Message { id, topic, reply_to, at, text } = message;
        let Some(text) = text else {
            return self.notice(out, topic, Some(id), "Only text works here.");
        };
        if topic.is_none() {
            return self.notice(out, None, Some(id), "Write in a project topic to reach its session.");
        }
        let project = match self.project_of_thread(topic, snap) {
            Ok(project) => project,
            Err(explain) => return self.notice(out, topic, Some(id), explain),
        };
        let mut pending = Pending { thread: topic, reply_to: Some(id), ..Pending::default() };
        let action = if let Some(Route::Ask { id: ask, part }) = reply_to.and_then(|id| self.route(id)) {
            match self.reply_to_ask(ask, part, &text, snap, now) {
                Err(explain) => return self.notice(out, topic, Some(id), &explain),
                Ok(None) => return,
                Ok(Some((action, answers))) => {
                    pending = Pending { reply_to: Some(id), ..answers };
                    action
                }
            }
        } else {
            match self.resolve(snap, project, reply_to, &text) {
                Resolved::Explain(explain) => return self.notice(out, topic, Some(id), &explain),
                Resolved::Act(action) => action,
                Resolved::Command(session, command) => {
                    let conversation = snap.session(&session).and_then(|s| s.claude_id.clone());
                    if command == Command::Clear {
                        // Always confirmed, so it does not matter how old the message is.
                        let about = Subject::Conversation { session, id: conversation };
                        return self.ask(about, Kind::Clear, snap, now);
                    }
                    Action::Command { session, conversation, command }
                }
            }
        };
        if now - at > STALE_AFTER {
            return self.confirm(action, pending, snap, out);
        }
        self.emit_act(from, action, pending, now, out);
    }

    /// The project of a topic: `None` inside a project topic is the Inbox.
    fn project_of_thread(
        &self,
        thread: Option<i64>,
        snap: &Snapshot,
    ) -> Result<Option<ProjectId>, &'static str> {
        if thread.is_some() && thread == self.memory.inbox.thread {
            return Ok(None);
        }
        self.memory
            .topics
            .iter()
            .find(|(pid, topic)| topic.thread == thread && snap.project(**pid).is_some())
            .map(|(pid, _)| Some(*pid))
            .ok_or("This topic is not a project.")
    }

    /// Where the text goes. A reply goes to what it answers; plain text goes
    /// to the active session, or answers the only question that it has open.
    fn resolve(
        &self,
        snap: &Snapshot,
        project: Option<ProjectId>,
        reply_to: Option<i64>,
        text: &str,
    ) -> Resolved {
        if let Some(route) = reply_to.and_then(|id| self.route(id)) {
            return match route {
                Route::Session(sid) => self.say_to(snap, &sid, text),
                Route::Card(key) => card_reply(snap, &key, text),
                Route::Ask { .. } => Resolved::Explain("That is over.".to_owned()),
            };
        }
        let Some(pid) = project else {
            return Resolved::Explain("Reply to a message of a session or a question.".to_owned());
        };
        let Some(active) = self.active(snap, pid) else {
            return Resolved::Explain("No Claude session is running in this project.".to_owned());
        };
        // A command is never the answer of a question, unless it replies to it.
        if commands::read(text).is_some() {
            return self.say_to(snap, &active.id, text);
        }
        // Only the turn's own message of a session is not pending; a session that asks is.
        let pending: Vec<Wait> = waits_of(snap)
            .into_iter()
            .filter(|w| w.session() == Some(&active.id))
            .filter(|w| !matches!(w, Wait::Session(s) if waits::state(s) == State::Waiting))
            .collect();
        match pending.as_slice() {
            [Wait::Question(q)] if q.choices.is_none() => {
                Resolved::Act(Action::AnswerQuestion { question: q.id, answer: Answer::text(text) })
            }
            _ => self.say_to(snap, &active.id, text),
        }
    }

    fn say_to(&self, snap: &Snapshot, sid: &str, text: &str) -> Resolved {
        let Some(session) = snap.session(sid).filter(|s| s.running()) else {
            return Resolved::Explain("That session has ended.".to_owned());
        };
        if waits::state(session) == State::Permission {
            return Resolved::Explain("It waits for a permission: answer on its card.".to_owned());
        }
        match commands::read(text) {
            Some(Err(why)) => Resolved::Explain(why),
            Some(Ok(_)) if !matches!(waits::state(session), State::Idle | State::Waiting) => {
                Resolved::Explain("It is working: wait until it ends, or stop it first.".to_owned())
            }
            Some(Ok(command)) => Resolved::Command(session.id.clone(), command),
            None => Resolved::Act(Action::Say { session: session.id.clone(), text: text.to_owned() }),
        }
    }

    /// A message that was too old: it is shown, with what it would do, and
    /// only sent when the user presses Send.
    fn confirm(&mut self, action: Action, pending: Pending, snap: &Snapshot, out: &mut Vec<Effect>) {
        let (thread, reply_to) = (pending.thread, pending.reply_to);
        let id = self.memory.next_stale;
        self.memory.next_stale = id.wrapping_add(1);
        self.stale.insert(id, Stale { action: action.clone(), pending });
        while self.stale.len() > STALE_KEEP {
            self.stale.pop_first();
        }
        let html = render::notice(&format!("Sent over 5 minutes ago. {}", describe(snap, &action)));
        let buttons = vec![vec![
            Button { text: "Send".into(), does: Press::Data(data::stale(id, true)), look: Look::Good },
            Button { text: "Discard".into(), does: Press::Data(data::stale(id, false)), look: Look::Plain },
        ]];
        self.call(
            out,
            Call::Send { topic: thread, reply_to, html, buttons, silent: true },
            super::Slot::Quiet,
        );
    }

    /// A button of the user. Each one answers its query: with an alert when
    /// it does nothing, which is always the case for a button that is over.
    pub(super) fn button(
        &mut self,
        from: &Sender,
        pressed: Pressed<'_>,
        snap: &Snapshot,
        now: Millis,
        out: &mut Vec<Effect>,
    ) {
        let Pressed { query, message, data } = pressed;
        let Some(cmd) = data::parse(data) else {
            return self.alert(out, query, "Out of date");
        };
        match cmd {
            data::Cmd::Permission { session, permission, allow } => {
                let Some(s) = snap.session(&session).filter(|s| s.running()) else {
                    return self.alert(out, query, "No longer needed");
                };
                let asked = s.live.permission.as_ref().is_some_and(|p| p.id == permission);
                if !asked || waits::state(s) != State::Permission {
                    return self.alert(out, query, "No longer needed");
                }
                let key = format!("{}@{}", s.id, s.live.since);
                let how = if allow { "Allowed here" } else { "Denied here" };
                if self.hold(&key, how, now).is_err() {
                    return self.alert(out, query, "Already answered");
                }
                let pending = self.pending_of(&key);
                self.ack(out, query);
                let action = Action::AnswerPermission { session, permission, allow };
                self.emit_act(from, action, pending, now, out);
            }
            data::Cmd::Option { question, index } => {
                let Some((key, q)) = self.open_question(snap, question) else {
                    return self.alert(out, query, "No longer needed");
                };
                let Some(choices) = q.choices.as_ref().filter(|c| index < c.options.len()) else {
                    return self.alert(out, query, "No longer needed");
                };
                let how = answered_text(&Answer::option(index), &choices.options);
                if self.hold(&key, &how, now).is_err() {
                    return self.alert(out, query, "Already answered");
                }
                let pending = self.pending_of(&key);
                self.ack(out, query);
                self.emit_act(
                    from,
                    Action::AnswerQuestion { question, answer: Answer::option(index) },
                    pending,
                    now,
                    out,
                );
            }
            data::Cmd::Toggle { question, index } => {
                let Some((key, q)) = self.open_question(snap, question) else {
                    return self.alert(out, query, "No longer needed");
                };
                let many = q.choices.as_ref().is_some_and(|c| c.many && index < c.options.len());
                if !many {
                    return self.alert(out, query, "No longer needed");
                }
                if let Some(card) = self.memory.cards.get_mut(&key) {
                    match card.chosen.iter().position(|i| *i == index) {
                        Some(at) => {
                            card.chosen.remove(at);
                        }
                        None => card.chosen.push(index),
                    }
                }
                self.ack(out, query);
            }
            data::Cmd::SendAnswer { question } => {
                let Some((key, q)) = self.open_question(snap, question) else {
                    return self.alert(out, query, "No longer needed");
                };
                let chosen = self.memory.cards.get(&key).map(|c| c.chosen.clone()).unwrap_or_default();
                if chosen.is_empty() {
                    return self.alert(out, query, "Choose an option first");
                }
                let options = q.choices.as_ref().map(|c| c.options.clone()).unwrap_or_default();
                let how = answered_text(&Answer { selected: chosen.clone(), ..Answer::default() }, &options);
                if self.hold(&key, &how, now).is_err() {
                    return self.alert(out, query, "Already answered");
                }
                let pending = self.pending_of(&key);
                self.ack(out, query);
                let answer = Answer { selected: chosen, ..Answer::default() };
                self.emit_act(from, Action::AnswerQuestion { question, answer }, pending, now, out);
            }
            data::Cmd::Stop { session, since } => {
                let working = snap.session(&session).is_some_and(|s| {
                    s.running() && s.live.since == since && waits::state(s) == State::Working
                });
                if !working {
                    return self.alert(out, query, "Already ended");
                }
                self.ack(out, query);
                let thread = self.thread(snap.session(&session).map(|s| s.project));
                self.emit_act(
                    from,
                    Action::Interrupt { session, since },
                    Pending { thread, ..Pending::default() },
                    now,
                    out,
                );
            }
            data::Cmd::Select { project, session } => {
                let running = snap.session(&session).is_some_and(|s| s.running() && s.project == project);
                if !running {
                    return self.alert(out, query, "No longer running");
                }
                self.memory.chosen.insert(project, session.clone());
                self.memory.used.insert(session, now);
                self.ack(out, query);
            }
            data::Cmd::Stale { id, send } => {
                let Some(stale) = self.stale.remove(&id) else {
                    return self.alert(out, query, "No longer needed");
                };
                if !send {
                    return self.ack(out, query);
                }
                self.ack(out, query);
                self.emit_act(from, stale.action, stale.pending, now, out);
            }
            data::Cmd::Shown { id, verb } => self.decide(from, query, id, verb, snap, now, out),
            data::Cmd::Ask { id, choice } => self.answer_ask(from, query, id, choice, snap, now, out),
            data::Cmd::Screen { session, again } => {
                let Some(s) = snap.session(&session).filter(|s| s.running()) else {
                    return self.alert(out, query, "No longer running");
                };
                self.ack(out, query);
                let screen =
                    ScreenTo { session: session.clone(), edit: message.filter(|_| again), said: None };
                let thread = self.thread(Some(s.project));
                let pending = Pending { thread, screen: Some(screen), ..Pending::default() };
                self.emit_act(from, Action::ReadScreen { session }, pending, now, out);
            }
        }
    }

    /// A button of the card of some work. It does something only while what the
    /// card showed is still so.
    #[expect(clippy::too_many_arguments, reason = "what every button needs")]
    fn decide(
        &mut self,
        from: &Sender,
        query: String,
        id: u64,
        verb: Verb,
        snap: &Snapshot,
        now: Millis,
        out: &mut Vec<Effect>,
    ) {
        let Some(about) = self.shown(id) else { return self.alert(out, query, "Out of date") };
        let Some(key) = card_of(&about, snap).filter(|_| about.holds(snap)) else {
            return self.alert(out, query, about.ended(snap, "No longer needed"));
        };
        if self.is_held(&key, now) {
            return self.alert(out, query, "Already answered");
        }
        let thread = self.memory.cards.get(&key).and_then(|card| self.thread(Some(card.project)));
        let wait = waits_of(snap).into_iter().find(|wait| key_of(wait) == key);
        let title = wait.map(|wait| wait.title(snap)).unwrap_or_default();
        let (action, how) = match (&about, verb) {
            (Subject::Flow { id: flow, revision }, Verb::Diff) => {
                self.ack(out, query);
                let asked = |slot: &Slot| matches!(slot, Slot::Act(p) if p.diff.as_ref().is_some_and(|(card, _)| *card == key));
                if self.busy(asked) {
                    return;
                }
                let action = Action::ReadDiff { flow: flow.clone(), revision: *revision };
                let pending = Pending { thread, diff: Some((key, title)), ..Pending::default() };
                return self.emit_act(from, action, pending, now, out);
            }
            (Subject::Flow { .. }, Verb::Approve) => {
                self.ack(out, query);
                return self.ask(about, Kind::Approve { messages: vec![] }, snap, now);
            }
            (Subject::Flow { .. }, Verb::Reject) => {
                self.ack(out, query);
                return self.ask(about, Kind::Reject, snap, now);
            }
            (
                Subject::Flow { id: flow, revision },
                Verb::RunChecks | Verb::AgentChecks | Verb::SkipChecks,
            ) => {
                let (how, done) = match verb {
                    Verb::RunChecks => (ChecksDecision::Run, "Checks started here"),
                    Verb::AgentChecks => (ChecksDecision::Agent, "Left to the agent, from here"),
                    _ => (ChecksDecision::Skip, "Went on without checks, from here"),
                };
                (Action::DecideChecks { flow: flow.clone(), revision: *revision, how }, done)
            }
            (Subject::Plan { id: plan, mark }, Verb::StartPlan) => {
                (Action::StartPlan { plan: plan.clone(), mark: *mark }, "Started here")
            }
            (Subject::Plan { id, mark }, Verb::Retry(index)) => {
                let Some(plan) = snap.plan(id) else { return self.alert(out, query, "Out of date") };
                // The mark says that they are the same stages, in the same order.
                let stage = broken(plan).nth(index).map(|stage| stage.id.clone());
                if stage.is_none() && plan.status == PlanStatus::Running {
                    return self.alert(out, query, "Out of date");
                }
                (Action::RetryPlan { plan: id.clone(), stage, mark: *mark }, "Tried again from here")
            }
            (Subject::Agent { .. }, Verb::StopAgent) => {
                self.ack(out, query);
                return self.ask(about, Kind::StopAgent, snap, now);
            }
            (Subject::Agent { .. }, Verb::HandOver) => {
                self.ack(out, query);
                let pending = Pending { thread, hand_over: Some(about), ..Pending::default() };
                return self.emit_act(from, Action::Backends, pending, now, out);
            }
            _ => return self.alert(out, query, "Out of date"),
        };
        self.ack(out, query);
        let pending = Pending { thread, card: Some(key), how: Some(how), ..Pending::default() };
        self.emit_act(from, action, pending, now, out);
    }

    /// Whether a card was answered here a moment ago, or the core still has the answer.
    fn is_held(&self, key: &str, now: Millis) -> bool {
        let answered = self.memory.cards.get(key).and_then(|card| card.answered.as_ref());
        self.is_deciding(key) || answered.is_some_and(|(_, at)| now - at < super::ANSWER_HOLD)
    }

    /// Answers a button with nothing: its spinner goes away.
    pub(super) fn ack(&mut self, out: &mut Vec<Effect>, query: String) {
        self.call(out, Call::AnswerButton { query, text: None, alert: false }, super::Slot::Quiet);
    }

    /// Answers a button with a short alert.
    pub(super) fn alert(&mut self, out: &mut Vec<Effect>, query: String, text: &str) {
        self.call(
            out,
            Call::AnswerButton { query, text: Some(text.to_owned()), alert: true },
            super::Slot::Quiet,
        );
    }

    /// Marks a card as answered here. Err if it already was, so pressing twice
    /// does nothing.
    fn hold(&mut self, key: &str, how: &str, now: Millis) -> Result<(), ()> {
        if self.is_held(key, now) {
            return Err(());
        }
        let Some(card) = self.memory.cards.get_mut(key) else { return Err(()) };
        card.answered = Some((how.to_owned(), now));
        Ok(())
    }

    fn pending_of(&self, key: &str) -> Pending {
        let thread = self.memory.cards.get(key).and_then(|card| self.thread(Some(card.project)));
        Pending { thread, card: Some(key.to_owned()), ..Pending::default() }
    }

    /// The open question with this id, and the key of its card.
    fn open_question(&self, snap: &Snapshot, question: i64) -> Option<(String, Question)> {
        waits_of(snap).into_iter().find_map(|w| {
            let key = key_of(&w);
            match w {
                Wait::Question(q) if q.id == question => Some((key, q)),
                _ => None,
            }
        })
    }
}

/// A reply to a card: the answer to its question, or nothing when it has no
/// text to take.
fn card_reply(snap: &Snapshot, key: &str, text: &str) -> Resolved {
    let wait = waits_of(snap).into_iter().find(|w| key_of(w) == key);
    match wait {
        Some(Wait::Question(q)) if q.choices.is_some() => Resolved::Act(Action::AnswerQuestion {
            question: q.id,
            answer: Answer { other: text.to_owned(), ..Answer::default() },
        }),
        Some(Wait::Question(q)) => {
            Resolved::Act(Action::AnswerQuestion { question: q.id, answer: Answer::text(text) })
        }
        Some(Wait::Flow(flow)) if flow.stage == Stage::Approval => Resolved::Explain(
            "Press Approve to see and change the commit messages, or Send back to say what should be different."
                .to_owned(),
        ),
        Some(_) => Resolved::Explain("Use the buttons on this card.".to_owned()),
        None => Resolved::Explain("That is over.".to_owned()),
    }
}

/// How much of a late message is shown before it is sent: nearly all that
/// fits, because the user decides with it.
const SHOWN: usize = 3_000;

/// What an action would do, for the user to read before it is sent. Names are
/// in bold; what the user wrote keeps no markup, so that the notice stays as written.
fn describe(snap: &Snapshot, action: &Action) -> String {
    match action {
        Action::Say { session, text } => {
            let who = snap.session(session).map_or_else(|| session.clone(), render::label);
            format!("To **{}**: {}", plain(&who), clip(&plain(text), SHOWN))
        }
        Action::AnswerQuestion { question, answer } => {
            let asked = snap
                .question(*question)
                .map_or_else(|| format!("q{question}"), |q| clip(&plain(&q.text), 160));
            format!("Answer \"{}\" with: {}", plain(&asked), answer_summary(snap, *question, answer))
        }
        Action::AnswerPermission { .. } => "Answer a permission.".to_owned(),
        Action::Interrupt { session, .. } => format!("Stop **{}**.", plain(session)),
        Action::Command { session, command: Command::Compact { instructions }, .. } => {
            let who = snap.session(session).map_or_else(|| session.clone(), render::label);
            let what = clip(&plain(instructions), SHOWN);
            format!("Compact the conversation of **{}**. {what}", plain(&who))
        }
        Action::Reject { feedback, .. } => {
            format!("Send the work back with: {}", clip(&plain(feedback), SHOWN))
        }
        // These are only done with buttons, which are not late.
        _ => "Do it now?".to_owned(),
    }
}

/// The answer as the user chose it: the options by their text, then the rest.
fn answer_summary(snap: &Snapshot, question: i64, answer: &Answer) -> String {
    let options = snap.question(question).and_then(|q| q.choices.as_ref()).map(|c| c.options.clone());
    let options = options.unwrap_or_default();
    let mut parts: Vec<String> = answer.selected.iter().filter_map(|i| options.get(*i).cloned()).collect();
    for rest in [&answer.other, &answer.text] {
        if !rest.trim().is_empty() {
            parts.push(rest.trim().to_owned());
        }
    }
    clip(&plain(&parts.join(", ")), SHOWN)
}

/// Without the characters that make markup in a notice.
pub(super) fn plain(text: &str) -> String {
    text.replace(['*', '`'], "'")
}

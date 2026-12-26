//! The cards of what waits, in the topic of its project, and the rings that
//! tell the phone about them.

use std::collections::BTreeSet;

use bc_domain::waits::{self, State, Wait};
use bc_proto::{Answer, Millis, PlanStage, PlanStatus, Session, Snapshot, Stage};

use super::data::Verb;
use super::subject::Subject;
use super::{Bot, CardMem, GRACE, RING_AFTER, RUNG, Slot, clip, data, hash_of, key_of, waits_of};
use crate::{Button, Buttons, Call, Effect, Look, Press, render};

/// What a card says, and its buttons.
pub(super) struct View {
    pub text: String,
    pub buttons: Buttons,
}

impl Bot {
    /// Posts the cards of what waits, settles the ones that are over, and
    /// rings for what waited long enough.
    pub(super) fn cards(&mut self, snap: &Snapshot, now: Millis, out: &mut Vec<Effect>) {
        let all = waits_of(snap);
        let keys: BTreeSet<String> = all.iter().map(key_of).collect();
        self.seen.retain(|key, _| keys.contains(key));
        for wait in &all {
            self.seen.entry(key_of(wait)).or_insert(now);
        }
        let mut open = BTreeSet::new();
        for wait in &all {
            let key = key_of(wait);
            let chosen = self.memory.cards.get(&key).map(|card| card.chosen.clone()).unwrap_or_default();
            let Some(view) = self.view(snap, wait, now, &chosen) else { continue };
            let card = self.memory.cards.entry(key.clone()).or_default();
            card.project = wait.project();
            card.session = wait.session().cloned();
            card.text = view.text.clone();
            card.about = Subject::of(wait);
            self.post_card(&key, &view.buttons, now, out);
            open.insert(key);
        }
        let over: Vec<String> =
            self.memory.cards.keys().filter(|key| !open.contains(*key)).cloned().collect();
        for key in over {
            self.settle(&key, snap, out);
        }
    }

    /// Sends or edits the card of a key, if it is not there yet or not up to date.
    /// Without a topic yet it waits: the wait is still open.
    fn post_card(&mut self, key: &str, buttons: &Buttons, now: Millis, out: &mut Vec<Effect>) {
        let Some(card) = self.memory.cards.get(key).cloned() else { return };
        let busy = self.busy(|slot| matches!(slot, Slot::Card { key: k, .. } if k.as_str() == key));
        if busy {
            return;
        }
        let Some(thread) = self.thread(Some(card.project)) else { return };
        let hash = hash_of(&card.text, buttons);
        // Telegram refused this text: it is not sent again until it changes.
        if card.refused == Some(hash) {
            return;
        }
        match card.message {
            None => {
                let call = Call::Send {
                    topic: Some(thread),
                    reply_to: None,
                    html: card.text.clone(),
                    buttons: buttons.clone(),
                    silent: true,
                };
                let slot = Slot::Card {
                    key: key.to_owned(),
                    project: card.project,
                    hash,
                    send: true,
                    settle: false,
                };
                self.call(out, call, slot);
            }
            Some(message) if card.hash != hash && self.throttled_edit(&format!("card-{key}"), now) => {
                let call = Call::Edit { message, html: card.text.clone(), buttons: buttons.clone() };
                let slot = Slot::Card {
                    key: key.to_owned(),
                    project: card.project,
                    hash,
                    send: false,
                    settle: false,
                };
                self.call(out, call, slot);
            }
            Some(_) => {}
        }
    }

    /// A card whose wait is over: edited with how it ended, and no buttons.
    fn settle(&mut self, key: &str, snap: &Snapshot, out: &mut Vec<Effect>) {
        let busy = self.busy(|slot| matches!(slot, Slot::Card { key: k, .. } if k.as_str() == key));
        // It says how it ended once the core has answered.
        if busy || self.is_deciding(key) {
            return;
        }
        let Some(card) = self.memory.cards.get(key).cloned() else { return };
        let Some(message) = card.message else {
            self.memory.cards.remove(key);
            return;
        };
        let how = Self::settled_how(&card, snap);
        let call = Call::Edit { message, html: render::settled(&card.text, &how), buttons: vec![] };
        let slot =
            Slot::Card { key: key.to_owned(), project: card.project, hash: 0, send: false, settle: true };
        self.call(out, call, slot);
    }

    /// How a card ended, for the user to read: here, in the app, or not needed any more.
    pub(super) fn settled_how(card: &CardMem, snap: &Snapshot) -> String {
        if let Some((how, _)) = &card.answered {
            return how.clone();
        }
        if let Some(about) = &card.about {
            return about.ended(snap, "Solved on the Mac").to_owned();
        }
        let running = match &card.session {
            None => true,
            Some(id) => snap.session(id).is_some_and(Session::running),
        };
        if running { "Answered on the Mac" } else { "No longer needed" }.to_owned()
    }

    /// What a wait shows, or nothing when it has no card of its own.
    pub(super) fn view(
        &mut self,
        snap: &Snapshot,
        wait: &Wait,
        now: Millis,
        chosen: &[usize],
    ) -> Option<View> {
        match wait {
            Wait::Session(s) => {
                if waits::state(s) == State::Permission
                    && let Some(permission) = &s.live.permission
                {
                    let text = render::permission(&render::label(s), permission);
                    let allow = Button {
                        text: "Allow once".into(),
                        does: Press::Data(data::permission(&s.id, permission.id, true)),
                        look: Look::Good,
                    };
                    let deny = Button {
                        text: "Deny".into(),
                        does: Press::Data(data::permission(&s.id, permission.id, false)),
                        look: Look::Bad,
                    };
                    return Some(View { text, buttons: vec![vec![allow], vec![deny]] });
                }
                // A turn that ended is its own message: no card for it. A wait
                // with no turn behind it gets one, after a short grace for the event.
                if self.memory.turns.contains_key(&s.id) {
                    return None;
                }
                let first = self.seen.get(&key_of(wait)).copied().unwrap_or(now);
                if now < first + GRACE {
                    return None;
                }
                Some(in_the_app(&render::label(s), &wait.message()))
            }
            Wait::Question(q) => {
                let who = wait.title(snap);
                let Some(choices) = &q.choices else {
                    let text = render::question(&who, &q.text, None, &[]);
                    return Some(View { text, buttons: vec![] });
                };
                let mut buttons: Buttons = choices
                    .options
                    .iter()
                    .enumerate()
                    .map(|(i, option)| {
                        let option = clip(option, 40);
                        if choices.many {
                            let mark = if chosen.contains(&i) { "✓ " } else { "" };
                            let text = format!("{mark}{option}");
                            vec![Button { text, does: Press::Data(data::toggle(q.id, i)), look: Look::Plain }]
                        } else {
                            let look = if i == choices.recommended { Look::Good } else { Look::Plain };
                            vec![Button { text: option, does: Press::Data(data::option(q.id, i)), look }]
                        }
                    })
                    .collect();
                if choices.many {
                    let send = Button {
                        text: "Send answer".into(),
                        does: Press::Data(data::send_answer(q.id)),
                        look: Look::Good,
                    };
                    buttons.push(vec![send]);
                }
                let text = render::question(&who, &q.text, Some(choices), chosen);
                Some(View { text, buttons })
            }
            Wait::Flow(_) | Wait::Plan(_) | Wait::Agent(_) => self.work_view(snap, wait, now),
        }
    }

    /// The card of work that waits for a decision, and what can be decided.
    fn work_view(&mut self, snap: &Snapshot, wait: &Wait, now: Millis) -> Option<View> {
        let title = wait.title(snap);
        let Some(about) = Subject::of(wait) else {
            return Some(in_the_app(&title, &wait.message()));
        };
        let id = self.show(about, now);
        let button = |text: &str, verb, look| Button {
            text: text.to_owned(),
            does: Press::Data(data::shown(id, verb)),
            look,
        };
        let (text, buttons) = match wait {
            Wait::Flow(flow) if flow.stage == Stage::Approval => {
                let mut rows = vec![];
                if !flow.repos.is_empty() {
                    rows.push(vec![button("See the changes", Verb::Diff, Look::Plain)]);
                }
                rows.push(vec![
                    button("Approve", Verb::Approve, Look::Good),
                    button("Send back", Verb::Reject, Look::Bad),
                ]);
                (render::approval(&title, flow), rows)
            }
            Wait::Flow(flow) => {
                let session = flow.session.as_ref().and_then(|id| snap.session(id));
                let said = session.and_then(|session| session.live.message.as_deref());
                let run = button("Run checks", Verb::RunChecks, Look::Good);
                let rows = match flow.stage {
                    Stage::AskChecks => vec![
                        vec![run, button("Don't run", Verb::SkipChecks, Look::Plain)],
                        vec![button("Let agent decide", Verb::AgentChecks, Look::Plain)],
                    ],
                    _ => vec![vec![run, button("Skip checks", Verb::SkipChecks, Look::Plain)]],
                };
                (render::stopped(&title, flow, said), rows)
            }
            Wait::Plan(plan) => {
                let rows = match plan.status {
                    PlanStatus::Draft => vec![vec![button("Start", Verb::StartPlan, Look::Good)]],
                    PlanStatus::Running => {
                        let broken: Vec<_> = waits::plan::broken(plan).collect();
                        let row = |(i, stage): (usize, &&PlanStage)| {
                            let text = if broken.len() == 1 {
                                "Try again".to_owned()
                            } else {
                                clip(&format!("Try again: {}", waits::plan::title(plan, &stage.id)), 60)
                            };
                            vec![button(&text, Verb::Retry(i), Look::Good)]
                        };
                        broken.iter().enumerate().map(row).collect()
                    }
                    _ => vec![vec![button("Try again", Verb::Retry(0), Look::Good)]],
                };
                (render::plan(plan), rows)
            }
            Wait::Agent(agent) => {
                let rows = vec![vec![
                    button("Hand over", Verb::HandOver, Look::Plain),
                    button("Stop", Verb::StopAgent, Look::Bad),
                ]];
                (render::agent(&title, agent), rows)
            }
            Wait::Session(_) | Wait::Question(_) => return None,
        };
        Some(View { text, buttons })
    }

    /// Whether the core was given an answer to this card, and did not say yet how it went.
    pub(super) fn is_deciding(&self, key: &str) -> bool {
        self.busy(|slot| matches!(slot, Slot::Act(pending) if pending.card.as_deref() == Some(key)))
    }

    /// A ring for each wait that is still there after [`RING_AFTER`]. Once only.
    pub(super) fn rings(&mut self, snap: &Snapshot, now: Millis, out: &mut Vec<Effect>) {
        let Some(inbox) = self.memory.inbox.thread else { return };
        let all = waits_of(snap);
        let keys: BTreeSet<String> = all.iter().map(key_of).collect();
        for wait in &all {
            let key = key_of(wait);
            if self.memory.rung.contains(&key) || self.memory.rings.contains_key(&key) {
                continue;
            }
            if self.busy(|slot| matches!(slot, Slot::Ring { key: k } if *k == key)) {
                continue;
            }
            // Its turn came from Telegram: that message rang already.
            if let Wait::Session(s) = wait
                && self.memory.turns.get(&s.id).is_some_and(|turned| turned.from_tg)
            {
                continue;
            }
            let first = self.seen.get(&key).copied().unwrap_or(now);
            if now < first + RING_AFTER {
                continue;
            }
            let project = snap.project(wait.project()).map_or(String::new(), |p| p.name.clone());
            let html = render::inbox(&project, &wait.title(snap), &wait.message());
            let buttons = self.ring_buttons(wait, inbox);
            self.memory.rung.push_back(key.clone());
            while self.memory.rung.len() > RUNG {
                self.memory.rung.pop_front();
            }
            let call = Call::Send { topic: Some(inbox), reply_to: None, html, buttons, silent: false };
            self.call(out, call, Slot::Ring { key });
        }
        let over: Vec<(String, i64)> = self
            .memory
            .rings
            .iter()
            .filter(|(key, _)| !keys.contains(*key))
            .map(|(key, message)| (key.clone(), *message))
            .collect();
        for (key, message) in over {
            if !self.busy(|slot| matches!(slot, Slot::Unring { key: k } if *k == key)) {
                self.call(out, Call::Delete { message }, Slot::Unring { key });
            }
        }
    }

    /// A link to the topic of the wait, if the bot has a name to make one with.
    fn ring_buttons(&self, wait: &Wait, inbox: i64) -> Buttons {
        let Some(username) = self.info.as_ref().map(|info| info.username.clone()) else { return vec![] };
        let thread = self.thread(Some(wait.project())).unwrap_or(inbox);
        let open = Button {
            text: "Open".into(),
            does: Press::Open(format!("https://t.me/{username}/{thread}")),
            look: Look::Plain,
        };
        vec![vec![open]]
    }
}

/// A wait that is only solved in the app.
fn in_the_app(who: &str, message: &str) -> View {
    View { text: render::in_the_app(who, message), buttons: vec![] }
}

/// The answer of a card, as the text that it is settled with.
pub(super) fn answered_text(answer: &Answer, options: &[String]) -> String {
    let picked: Vec<&str> =
        answer.selected.iter().filter_map(|i| options.get(*i).map(String::as_str)).collect();
    if picked.is_empty() {
        "Answered here".to_owned()
    } else {
        format!("Answered here: {}", picked.join(", "))
    }
}

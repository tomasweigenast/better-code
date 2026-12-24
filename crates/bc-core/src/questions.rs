//! What agents ask the user, and those who wait for the answer.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, anyhow, bail, ensure};
use bc_proto::{Answer, Change, Choices, Origin, Question, QuestionId, check_question, now, render_answer};
use bc_store::Outcome;

use crate::core::State;
use crate::live::clip;
use crate::notes::Caller;
use crate::{Core, log};

impl Core {
    pub(crate) fn ask(
        self: &Arc<Self>,
        origin: &Origin,
        text: &str,
        choices: Option<Choices>,
        risks: Option<Vec<String>>,
    ) -> Result<Question> {
        check_question(text, choices.as_ref()).map_err(|e| anyhow!(e))?;
        let Caller { project, agent, session, .. } = self.caller(origin)?;
        let mut state = self.state();
        ensure!(!state.closing, "the core is stopping");
        if let Some(agent) = &agent {
            // Nothing would close its question.
            ensure!(state.work.contains_key(&agent.id), "agent {} has ended: it can't ask", agent.id);
        }
        // The same for a session that ended, but its terminal may outlive it.
        let here = |id: &str| state.snapshot.session(id).is_some_and(|s| agent.is_some() || s.running());
        let session = session.map(|s| s.id).filter(|id| here(id));
        let owner = (agent.as_ref().map(|a| a.id.clone()), session.clone());
        let open = open_risks_of(&state, &owner);
        let ids = match risks {
            // Work with open risks: a question must say which one it is about.
            None if !open.is_empty() => {
                let all: Vec<_> = open.iter().map(|risk| risk.id.as_str()).collect();
                bail!(
                    "this work has open risks ({}): say which one the question is about with --risk <id>, \
                     or --risk none if it is about something else",
                    all.join(", ")
                )
            }
            None => vec![],
            Some(ids) => ids,
        };
        let (choices, linked) = match (ids.is_empty(), choices) {
            (true, choices) => (choices, None),
            (false, _) if open.is_empty() => bail!("this work has no open risks to ask about"),
            (false, choices) => {
                let titles = ids
                    .iter()
                    .map(|id| {
                        open.iter()
                            .find(|risk| risk.id.eq_ignore_ascii_case(id))
                            .map(|risk| risk.title.clone())
                            .with_context(|| format!("{id} is not an open risk of this work"))
                    })
                    .collect::<Result<Vec<_>>>()?;
                let accept = format!("Leave it as it is, and don't stop for it again: {}", titles.join("; "));
                let mut choices = choices.unwrap_or(Choices { options: vec![], recommended: 0, many: false });
                choices.options.push(accept);
                let option = choices.options.len() - 1;
                (Some(choices), Some((option, ids)))
            }
        };
        let question = Question {
            id: 0,
            project,
            session,
            agent: agent.map(|a| a.id),
            text: text.trim().to_owned(),
            choices,
            asked_at: now(),
        };
        let question = self.add_question(&mut state, question)?;
        if let Some((option, ids)) = linked {
            let flow = flow_with_risks(&state, &owner, &ids);
            if let Some(flow) = flow {
                self.step(&mut state, &flow, |flow, _| {
                    flow.machine.ask_risks(question.id, option, &ids).map(|_| vec![])
                })?;
            }
        }
        Ok(question)
    }

    fn add_question(&self, state: &mut State, question: Question) -> Result<Question> {
        let question = self.store.add_question(question)?;
        self.publish(state, Change::Question(question.clone()));
        Ok(question)
    }

    /// Asks whether an agent may do something. It is denied if the agent ends
    /// before there is an answer.
    pub(crate) fn approve(&self, agent: &str, action: &str) -> bool {
        let ask = || {
            let mut state = self.state();
            let agent = state.snapshot.agent(agent).filter(|a| state.work.contains_key(&a.id))?.clone();
            // As code, whatever it contains.
            let action: String = clip(action, 2000).lines().map(|line| format!("\n    {line}")).collect();
            let question = Question {
                id: 0,
                project: agent.project,
                session: agent.session,
                agent: Some(agent.id),
                text: format!("Allow this to {} ({})?\n{action}", agent.role, agent.backend),
                choices: Some(Choices {
                    options: vec!["Allow once".into(), "Deny".into()],
                    recommended: 1,
                    many: false,
                }),
                asked_at: now(),
            };
            let question = self.add_question(&mut state, question);
            let question = question.inspect_err(|e| log!("asking for approval: {e:#}")).ok()?;
            state.approvals.insert(question.id, false);
            Some(question.id)
        };
        let Some(id) = ask() else { return false };
        let _ = self.wait_answer(id, None, &AtomicBool::new(false));
        self.state().approvals.remove(&id).unwrap_or(false)
    }

    pub(crate) fn answer(self: &Arc<Self>, id: QuestionId, answer: &Answer) -> Result<()> {
        let mut state = self.state();
        let Some(question) = state.snapshot.question(id) else { return Err(self.not_pending(id)) };
        let text = render_answer(question.choices.as_ref(), answer).map_err(|e| anyhow!(e))?;
        // Saved before the agent hears the answer, so it survives a restart.
        if let Some(flow) = state
            .flows
            .iter()
            .find(|(_, flow)| flow.machine.asked_option(id).is_some())
            .map(|(flow, _)| flow.clone())
        {
            let selected = answer.selected.clone();
            self.step(&mut state, &flow, |flow, _| {
                flow.machine.answered(id, &selected, &text);
                Ok(vec![])
            })?;
        }
        self.store.close_question(id, Some(&text))?;
        if let Some(allowed) = state.approvals.get_mut(&id) {
            *allowed = answer.selected.contains(&0);
        }
        self.question_closed(&mut state, id);
        Ok(())
    }

    pub(crate) fn dismiss(&self, id: QuestionId) -> Result<()> {
        let mut state = self.state();
        if state.snapshot.question(id).is_none() {
            return Err(self.not_pending(id));
        }
        self.store.close_question(id, None)?;
        self.question_closed(&mut state, id);
        Ok(())
    }

    /// Dismisses the questions that nobody waits for any more.
    pub(crate) fn close_questions(&self, state: &mut State, which: impl Fn(&Question) -> bool) {
        let ids: Vec<_> = state.snapshot.questions.iter().filter(|q| which(q)).map(|q| q.id).collect();
        for id in ids {
            if let Err(e) = self.store.close_question(id, None) {
                log!("closing question q{id}: {e:#}");
            }
            self.question_closed(state, id);
        }
    }

    fn question_closed(&self, state: &mut State, id: QuestionId) {
        let agent = state.snapshot.question(id).and_then(|q| q.agent.as_deref());
        if let Some(work) = agent.and_then(|agent| state.work.get_mut(agent)) {
            work.answered = Some(Instant::now());
        }
        self.publish(state, Change::QuestionClosed(id));
    }

    fn not_pending(&self, id: QuestionId) -> anyhow::Error {
        match self.store.question_outcome(id) {
            Ok(None) => anyhow!("there is no question q{id}"),
            Ok(Some(Outcome::Answered(_))) => anyhow!("question q{id} was already answered"),
            Ok(Some(_)) => anyhow!("question q{id} was dismissed: it needs no answer any more"),
            Err(e) => e,
        }
    }

    /// The answer, or None if there is none in that time or `gone` says that
    /// nobody wants it any more.
    pub(crate) fn wait_answer(
        &self,
        id: QuestionId,
        limit: Option<Duration>,
        gone: &AtomicBool,
    ) -> Result<Option<String>> {
        // A limit too far away is none.
        let until = limit.and_then(|limit| Instant::now().checked_add(limit));
        let mut state = self.state();
        while state.snapshot.question(id).is_some() {
            ensure!(!state.closing, "the core is stopping");
            if gone.load(Ordering::Relaxed) || until.is_some_and(|until| Instant::now() >= until) {
                return Ok(None);
            }
            match until {
                Some(until) => drop(self.changed.wait_until(&mut state, until)),
                None => self.changed.wait(&mut state),
            }
        }
        drop(state);
        match self.store.question_outcome(id)? {
            Some(Outcome::Answered(text)) => Ok(Some(text)),
            Some(_) => bail!("question q{id} was dismissed: there will be no answer"),
            None => bail!("there is no question q{id}"),
        }
    }
}

/// The open risks of the work that an agent or a session does, if it is fixing them.
fn open_risks_of(state: &State, owner: &(Option<String>, Option<String>)) -> Vec<bc_domain::Settled> {
    state.flows.values().filter(|flow| owns(flow, owner)).flat_map(|flow| flow.machine.open_risks()).collect()
}

/// The work that owns the question and has these open risks.
fn flow_with_risks(
    state: &State,
    owner: &(Option<String>, Option<String>),
    ids: &[String],
) -> Option<String> {
    state.flows.iter().find_map(|(id, flow)| {
        let open = owns(flow, owner)
            && flow
                .machine
                .open_risks()
                .iter()
                .any(|risk| ids.iter().any(|id| risk.id.eq_ignore_ascii_case(id)));
        open.then(|| id.clone())
    })
}

fn owns(flow: &crate::flow::FlowState, owner: &(Option<String>, Option<String>)) -> bool {
    let flow = flow.flow();
    (owner.0.is_some() && flow.agent == owner.0) || (owner.1.is_some() && flow.session == owner.1)
}

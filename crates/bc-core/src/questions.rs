//! What agents ask the user, and those who wait for the answer.

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use anyhow::{Result, anyhow, bail, ensure};
use bc_proto::{Answer, Change, Choices, Origin, Question, QuestionId, check_question, now, render_answer};
use bc_store::Outcome;

use crate::core::State;
use crate::live::clip;
use crate::notes::Caller;
use crate::{Core, log};

impl Core {
    pub(crate) fn ask(&self, origin: &Origin, text: &str, choices: Option<Choices>) -> Result<Question> {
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
        let question = Question {
            id: 0,
            project,
            session,
            agent: agent.map(|a| a.id),
            text: text.trim().to_owned(),
            choices,
            asked_at: now(),
        };
        self.add_question(&mut state, question)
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

    pub(crate) fn answer(&self, id: QuestionId, answer: &Answer) -> Result<()> {
        let mut state = self.state();
        let Some(question) = state.snapshot.question(id) else { return Err(self.not_pending(id)) };
        let text = render_answer(question.choices.as_ref(), answer).map_err(|e| anyhow!(e))?;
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

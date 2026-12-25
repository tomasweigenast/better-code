//! What a review says about the acceptance criteria of its stage. Only a
//! review agent counts; what it says that is not met is a risk of the stage,
//! so the rounds and the Inbox handle it like any other.

use std::sync::Arc;

use anyhow::{Context, Result, ensure};
use bc_domain::plan;
use bc_proto::{NOTE_TITLE_MAX, NewNote, NoteKind, Origin, PlanRef, Proof};

use crate::Core;
use crate::core::State;

impl Core {
    pub(crate) fn answer_criterion(
        self: &Arc<Self>,
        origin: &Origin,
        number: usize,
        met: bool,
        basis: &str,
    ) -> Result<()> {
        let basis = basis.trim();
        ensure!(!basis.is_empty(), "say on what you based it: one line");
        ensure!(!basis.contains(['\n', '\r']), "the reason has to be one line");
        let length = basis.chars().count();
        ensure!(length <= NOTE_TITLE_MAX, "the reason has {length} characters, at most {NOTE_TITLE_MAX}");
        let caller = self.caller(origin)?;
        let agent = caller.agent.context("only the review of a stage can say whether a criterion is met")?;
        ensure!(
            agent.role == "review",
            "only the review of a stage can say whether a criterion is met, not {}",
            agent.role
        );
        let of = caller.plan.filter(|of| of.stage.is_some()).context("the review is not of a stage")?;
        let stage = of.stage.clone().unwrap_or_default();
        let (proof, title) = if met {
            (Proof::Reviewed { basis: basis.into() }, None)
        } else {
            let why = basis.to_owned();
            (Proof::Unmet { why }, Some(format!("criterion {number} of {stage} is not met: {basis}")))
        };
        {
            let mut state = self.state();
            self.change_plan(&mut state, &of.plan, |plan| {
                plan::prove(&mut plan.plan, &stage, number, proof)
            })?;
        }
        if let Some(title) = title {
            self.add_note(origin, NewNote { kind: NoteKind::Risk, title, body: String::new() })?;
        }
        Ok(())
    }

    /// Before the reviews of a stage run again, the answers of the last ones
    /// are forgotten. The proofs of the tests stay.
    pub(crate) fn forget_reviews(self: &Arc<Self>, state: &mut State, of: &PlanRef) {
        let Some(stage) = of.stage.clone() else { return };
        self.change_plan_or_log(state, &of.plan, |plan| plan::forget_reviews(&mut plan.plan, &stage));
    }
}

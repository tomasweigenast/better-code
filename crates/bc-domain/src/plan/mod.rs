//! Plans: what a `plan.yml` can say, and what happens with its stages.

mod check;
mod close;
mod criteria;
mod edit;
mod format;
mod graph;
mod names;
mod places;
mod run;
mod stage;

pub use check::{check, traces};
pub use close::{merge_again, next_step, retry_end, step};
pub use criteria::{evidence, forget_reviews, label, listed, numbered, proof, prove, text as criterion_text};
pub use criteria::{parse_sheet, sheet};
pub use edit::{edit_settings, edit_stage, set_check_agent, set_criteria, switch_stage};
pub use format::{mentioned, parse};
pub use graph::{ancestors, merge_order, waves};
pub use names::{ids, pr_branch, pr_title, stage_branches};
pub use places::{Place, PlaceRepo, check_places, declared_repos, message_for, notices};
pub use run::{begin, cancel, create, done, failed, ready, retry, running, start};
pub use stage::{StageRun, resolve};

#[cfg(test)]
mod testing {
    use std::collections::BTreeMap;

    use bc_proto::{Plan, PlanSpec};

    use super::{Place, PlaceRepo};

    pub fn spec(text: &str) -> PlanSpec {
        super::parse(text, &BTreeMap::new()).unwrap_or_else(|error| panic!("{error:#}\n{text}"))
    }

    /// Submitted, with these stages.
    pub fn draft(text: &str) -> Plan {
        let spec = spec(text);
        super::create(spec.name.clone(), 1, spec, vec![], 0)
    }

    pub fn started(text: &str) -> Plan {
        let mut plan = draft(text);
        super::start(&mut plan, 1).unwrap();
        plan
    }

    /// `api` (the primary one) and `lib` share a repository; `web` has its
    /// own, and `docs` none.
    pub fn places() -> Vec<Place> {
        let repo = |name: &str| Some(PlaceRepo { root: format!("/w/{name}").into(), name: name.into() });
        let place = |alias: &str, path: &str, repo| Place {
            alias: alias.into(),
            primary: alias == "api",
            path: path.into(),
            repo,
        };
        vec![
            place("web", "/w/web", repo("web")),
            place("api", "/w/back/api", repo("back")),
            place("lib", "/w/back/lib", repo("back")),
            place("docs", "/w/docs", None),
        ]
    }

    #[track_caller]
    pub fn fails<T>(result: anyhow::Result<T>, with: &str) {
        let error = format!("{:#}", result.err().expect("it has to fail"));
        assert!(error.contains(with), "{error:?} does not say {with:?}");
    }
}

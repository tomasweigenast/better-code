//! The end of a plan: how the work of the stages comes together, and how far
//! it got in each repository.

use bc_proto::{CommitInfo, Flow, Plan, PlanId, PlanRef, PlanRepo, PlanStatus, StepState};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::link::Link;
use gpui_kit::component::{ActiveTheme, Icon, Sizable, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;

use super::criteria;
use super::stage::{commit_list, scrolls};
use super::{alert, detail_header};
use crate::checks_view::ChecksView;
use crate::core::Core;
use crate::flow_view::{boxed, dismissed_section, go_to_agent, named, section};
use crate::model::plan;
use crate::names;
use crate::state_icon::step_icon;

/// With more, only the last ones are shown.
const COMMITS: usize = 12;

pub struct EndView {
    plan: PlanId,
    core: Entity<Core>,
    checks: Entity<ChecksView>,
    _subscription: Subscription,
}

impl EndView {
    pub fn new(plan: PlanId, cx: &mut Context<Self>) -> Self {
        let core = Core::global(cx);
        let end = PlanRef { plan: plan.clone(), stage: None };
        Self {
            plan,
            checks: cx.new(|cx| ChecksView::new(end.flow(), cx)),
            _subscription: cx.observe(&core, |_, _, cx| cx.notify()),
            core,
        }
    }

    fn render_steps(&self, plan: &Plan, cx: &App) -> impl IntoElement + use<> {
        let theme = cx.theme();
        let muted = theme.muted_foreground;
        let snapshot = &self.core.read(cx).snapshot;
        let steps: Vec<_> = plan
            .finish
            .iter()
            .map(|step| {
                let name = plan::step_name(step.kind);
                let detail = step.detail.clone().filter(|detail| !detail.trim().is_empty());
                let detail = detail.map(|detail| {
                    let failed = step.state == StepState::Failed;
                    div()
                        .id(named("step-detail", name))
                        .test_support()
                        .aria_label(detail.clone())
                        .text_sm()
                        .text_color(if failed { theme.danger } else { muted })
                        .child(names::stand_out(detail, &names::of_plan(plan), cx))
                });
                let agent = step.agent.as_ref().filter(|id| snapshot.agent(id).is_some()).map(|id| {
                    Button::new(named("step-agent", name))
                        .xsmall()
                        .ghost()
                        .label("See what it did")
                        .on_click(go_to_agent(id.clone()))
                });
                h_flex()
                    .items_start()
                    .gap_2()
                    .px_3()
                    .py_2()
                    .child(div().flex_shrink_0().mt(rems(0.2)).child(step_icon(step.state, cx)))
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .child(
                                div()
                                    .text_sm()
                                    .when(step.state == StepState::Pending, |name| name.text_color(muted))
                                    .child(name),
                            )
                            .children(detail),
                    )
                    .children(agent)
            })
            .collect();
        boxed(cx).children(steps)
    }

    fn render_repo(&self, plan: &Plan, repo: &PlanRepo, cx: &App) -> impl IntoElement + use<> {
        let theme = cx.theme();
        let muted = theme.muted_foreground;
        let (icon, color) = match repo {
            _ if repo.problem.is_some() => (IconName::CircleX, theme.danger),
            _ if repo.integrated => (IconName::CircleCheck, theme.success),
            _ if repo.result.is_some() => (IconName::GitMerge, theme.info),
            _ => (IconName::CircleDashed, muted),
        };
        let state = plan::repo_state(plan, repo);
        let head = h_flex()
            .id(named("end-repo", &repo.name))
            .test_support()
            .aria_label(format!("{}: {state}", repo.name))
            .items_start()
            .gap_2()
            .text_sm()
            .child(Icon::new(icon).small().flex_shrink_0().text_color(color).mt(rems(0.2)))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(div().font_weight(FontWeight::SEMIBOLD).child(repo.name.clone()))
                    .child(div().text_color(muted).child(names::stand_out(state, &names::of_plan(plan), cx))),
            );
        let problem = repo.problem.clone().map(|text| {
            alert(
                named("end-problem", &repo.name),
                IconName::CircleX,
                theme.danger,
                text,
                &names::of_plan(plan),
                cx,
            )
        });
        let link = repo.pr.clone().map(|address| {
            h_flex()
                .gap_2()
                .text_sm()
                .child(Icon::new(IconName::GitPullRequest).small().text_color(muted))
                .child(Link::new(named("end-pr", &repo.name)).href(address.clone()).child(address))
        });
        let commits = (!repo.commits.is_empty()).then(|| {
            let more = repo.commits.len().saturating_sub(COMMITS);
            let some: &[CommitInfo] = &repo.commits[..repo.commits.len() - more];
            v_flex().gap_1().child(commit_list(some, cx)).when(more > 0, |list| {
                list.child(div().text_xs().text_color(muted).child(format!("And {more} more")))
            })
        });
        let more = v_flex().pl_6().gap_3().children(problem).children(link).children(commits);
        let has_more = repo.problem.is_some() || repo.pr.is_some() || !repo.commits.is_empty();
        boxed(cx).p_3().gap_3().child(head).when(has_more, |repo| repo.child(more))
    }

    fn flow<'a>(&self, cx: &'a App) -> Option<&'a Flow> {
        let end = PlanRef { plan: self.plan.clone(), stage: None };
        self.core.read(cx).snapshot.flow(&end.flow())
    }
}

impl Render for EndView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let view = v_flex().size_full().min_w_0().bg(cx.theme().background);
        let Some(plan) = self.core.read(cx).snapshot.plan(&self.plan).cloned() else { return view };
        let icon = Icon::new(IconName::GitMerge).small().text_color(cx.theme().muted_foreground);
        let about = match plan.status {
            PlanStatus::Closing | PlanStatus::Done => plan::describe(&self.core.read(cx).snapshot, &plan),
            _ => "When every stage is done".into(),
        };
        let flow = self.flow(cx);
        let reason = flow.filter(|flow| flow.needs_user()).and_then(|flow| flow.reason.clone());
        let reason = reason.map(|text| {
            alert("end-reason", IconName::TriangleAlert, cx.theme().warning, text, &names::of_plan(&plan), cx)
        });
        let checks = flow.is_some_and(|flow| !flow.checks.is_empty());
        let checks = checks.then(|| section("Tests", cx).child(self.checks.clone()));
        let repos: Vec<_> = plan.repos.iter().map(|repo| self.render_repo(&plan, repo, cx)).collect();
        let column = v_flex()
            .px_4()
            .py_3()
            .gap_6()
            .max_w(rems(56.))
            .children(reason)
            .children(flow.and_then(|flow| dismissed_section(flow, cx)))
            .child(section("Steps", cx).child(self.render_steps(&plan, cx)))
            .children(criteria::end_section(&plan, cx))
            .children(checks)
            .child(section("Repositories", cx).children(repos));
        view.child(detail_header(
            icon.into_any_element(),
            "All together",
            names::stand_out(about, &names::of_plan(&plan), cx),
            cx,
        ))
        .child(div().flex_1().min_h_0().child(scrolls("end-body", column)))
    }
}

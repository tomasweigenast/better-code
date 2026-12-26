//! What a plan is for, and how it runs.

use std::rc::Rc;

use bc_proto::{
    AgentChoice, FinishKind, OnDone, Origin, Plan, PlanId, PlanSettings, PlanStatus, Request, StepKind,
    TestsBy,
};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::Button;
use gpui_kit::component::menu::{DropdownMenu, PopupMenuItem};
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{ActiveTheme, Disableable, Icon, Sizable, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;

use super::detail_header;
use super::stage::scrolls;
use crate::core::{Core, show_error};
use crate::flow_view::section;
use crate::model::checks::with_current;
use crate::model::plan;
use crate::prose::prose;
use crate::workflow_form::choosers;

pub struct AboutView {
    plan: PlanId,
    core: Entity<Core>,
    /// What the user chose, until the core has it.
    pending: Option<PlanSettings>,
    /// How many changes were sent: only the last answer counts.
    sent: usize,
    _subscription: Subscription,
}

impl AboutView {
    pub fn new(plan: PlanId, cx: &mut Context<Self>) -> Self {
        let core = Core::global(cx);
        let _subscription = cx.observe(&core, |_, _, cx| cx.notify());
        Self { plan, core, pending: None, sent: 0, _subscription }
    }

    fn settings(&self, cx: &App) -> Option<PlanSettings> {
        let saved = || self.core.read(cx).snapshot.plan(&self.plan).map(|plan| (&plan.spec).into());
        self.pending.clone().or_else(saved)
    }

    fn change(
        &mut self,
        change: impl FnOnce(&mut PlanSettings),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(mut settings) = self.settings(cx) else { return };
        change(&mut settings);
        self.pending = Some(settings.clone());
        self.sent += 1;
        let sent = self.sent;
        let request = Request::EditPlan {
            origin: Origin::default(),
            plan: self.plan.clone(),
            settings: Box::new(settings),
        };
        let reply = Core::request(request, cx);
        cx.spawn_in(window, async move |this, cx| {
            let reply = reply.await;
            // Fails when it was closed.
            let _ = this.update_in(cx, |this, window, cx| {
                if this.sent == sent {
                    this.pending = None;
                }
                if let Err(e) = reply {
                    show_error(&e, window, cx);
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn render_parallel(&self, settings: &PlanSettings, locked: bool, cx: &mut Context<Self>) -> AnyElement {
        let current = settings.max_parallel;
        let options = with_current(&[1, 2, 3, 4, 6, 8], Some(current));
        let label = |n: usize| if n == 1 { "One stage".to_owned() } else { format!("{n} stages") };
        let view = cx.entity().downgrade();
        Button::new("max-parallel")
            .small()
            .outline()
            .accessibility_label(format!("At the same time: {}", label(current)))
            .label(label(current))
            .dropdown_caret(true)
            .disabled(locked)
            .dropdown_menu_with_anchor(Anchor::TopRight, move |menu, _, _| {
                options.iter().fold(menu, |menu, n| {
                    let (view, n) = (view.clone(), *n);
                    let item = PopupMenuItem::new(label(n)).checked(n == current);
                    menu.item(item.on_click(move |_, window, cx| {
                        // Fails when it was closed.
                        let _ = view.update(cx, |view, cx| view.change(|s| s.max_parallel = n, window, cx));
                    }))
                })
            })
            .into_any_element()
    }

    /// The plan's default: a stage that does not set its own choice waits for
    /// the user's OK once its checks pass.
    fn render_wait_for_ok(
        &self,
        settings: &PlanSettings,
        locked: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let waits = settings.defaults.on_done.unwrap_or_default() == OnDone::Ask;
        let control = Switch::new(SharedString::from("wait-for-ok"))
            .checked(waits)
            .accessibility_label("Wait for my OK after every stage")
            .disabled(locked)
            .on_change(cx.listener(move |this, on: &bool, window, cx| {
                this.change(
                    |settings| settings.defaults.on_done = Some(if *on { OnDone::Ask } else { OnDone::Auto }),
                    window,
                    cx,
                );
            }));
        row(
            "Wait for my OK after every stage",
            "Each stage waits for your OK once its checks pass, before the next one starts, \
             running ones included. A stage that sets its own choice keeps it. Turning it off \
             does not approve a stage that is already waiting.",
            control.into_any_element(),
            cx,
        )
        .into_any_element()
    }

    /// Who writes the tests of the stages that do not choose it. Shown only when
    /// some stage of the plan has the tests check.
    fn render_tests_by(
        &self,
        plan: &Plan,
        settings: &PlanSettings,
        locked: bool,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let tests = {
            let core = self.core.read(cx);
            let project = core.snapshot.project(plan.project);
            let config = core.config(plan.project).cloned().unwrap_or_default();
            plan::plan_has_tests(plan, project, &config)
        };
        if !tests {
            return None;
        }
        let current = settings.defaults.tests_by.unwrap_or_default();
        let view = cx.entity().downgrade();
        let button = Button::new("tests-by")
            .small()
            .outline()
            .accessibility_label(format!("Who writes the tests: {}", plan::tests_by_name(current)))
            .label(plan::tests_by_name(current))
            .dropdown_caret(true)
            .disabled(locked)
            .dropdown_menu_with_anchor(Anchor::TopRight, move |menu, _, _| {
                [TestsBy::Check, TestsBy::Implementer].into_iter().fold(menu, |menu, choice| {
                    let view = view.clone();
                    let item = PopupMenuItem::new(plan::tests_by_name(choice)).checked(choice == current);
                    menu.item(item.on_click(move |_, window, cx| {
                        // Fails when it was closed.
                        let _ = view.update(cx, |view, cx| {
                            view.change(|s| s.defaults.tests_by = Some(choice), window, cx);
                        });
                    }))
                })
            });
        let help = "The stages with the tests check that do not choose their own. A stage that has \
                    started keeps what it had.";
        Some(row("Who writes the tests", help, button.into_any_element(), cx).into_any_element())
    }

    fn render_step(
        &self,
        kind: FinishKind,
        settings: &PlanSettings,
        locked: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let name = plan::step_name(kind);
        let control = Switch::new(SharedString::from(format!("finish-{kind:?}").to_lowercase()))
            .checked(settings.finish.contains(&kind))
            .accessibility_label(name)
            .disabled(locked)
            .on_change(cx.listener(move |this, on: &bool, window, cx| {
                this.change(|settings| plan::set_step(&mut settings.finish, kind, *on), window, cx);
            }));
        row(name, plan::step_help(kind), control.into_any_element(), cx).into_any_element()
    }

    fn render_agent(
        &self,
        id: &'static str,
        title: &'static str,
        choice: &AgentChoice,
        change: fn(&mut PlanSettings, AgentChoice),
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let view = cx.entity().downgrade();
        let choose = move |choice: AgentChoice, window: &mut Window, cx: &mut App| {
            // Fails when it was closed.
            let _ = view.update(cx, |view, cx| view.change(|s| change(s, choice), window, cx));
        };
        v_flex()
            .gap_1()
            .child(div().text_sm().child(title))
            .child(h_flex().flex_wrap().items_start().gap_3().children(choosers(
                id,
                choice,
                true,
                Rc::new(choose),
                cx,
            )))
            .into_any_element()
    }

    /// For the stages that said who runs a check of a kind by themselves.
    fn render_everywhere(
        &self,
        plan: &Plan,
        kind: StepKind,
        choice: &AgentChoice,
        cx: &App,
    ) -> Option<impl IntoElement + use<>> {
        let others = plan::with_other_agent(plan, kind, choice);
        if others == 0 || choice.backend.is_none() {
            return None;
        }
        let request = Request::SetCheckAgent {
            origin: Origin::default(),
            plan: plan.id.clone(),
            kind,
            choice: choice.clone(),
            everywhere: true,
        };
        let text = match others {
            1 => "1 stage chose another one".to_owned(),
            n => format!("{n} stages chose another one"),
        };
        Some(
            h_flex()
                .gap_2()
                .child(div().text_xs().text_color(cx.theme().muted_foreground).child(text))
                .child(
                    Button::new(SharedString::from(format!("everywhere-{kind:?}").to_lowercase()))
                        .xsmall()
                        .label("Use this one there too")
                        .on_click(move |_, window, cx| Core::send(request.clone(), window, cx)),
                ),
        )
    }
}

/// An option with what it means under its name.
fn row(name: &'static str, help: &'static str, control: AnyElement, cx: &App) -> Div {
    h_flex()
        .items_start()
        .gap_4()
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .child(div().text_sm().child(name))
                .child(div().text_xs().text_color(cx.theme().muted_foreground).child(help)),
        )
        .child(div().flex_shrink_0().child(control))
}

impl Render for AboutView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let view = v_flex().size_full().min_w_0().bg(cx.theme().background);
        let plan = self.core.read(cx).snapshot.plan(&self.plan).cloned();
        let Some((plan, settings)) = plan.zip(self.settings(cx)) else { return view };
        let locked = matches!(plan.status, PlanStatus::Closing | PlanStatus::Done);
        let icon = Icon::new(IconName::SlidersHorizontal).small().text_color(cx.theme().muted_foreground);
        let about = Some(plan.spec.description.trim())
            .filter(|text| !text.is_empty())
            .map(|text| div().text_sm().child(prose("plan-description", text.to_owned())));
        let parallel = self.render_parallel(&settings, locked, cx);
        let wait = self.render_wait_for_ok(&settings, locked, cx);
        let tests_by = self.render_tests_by(&plan, &settings, locked, cx);
        let steps: Vec<_> =
            plan::STEPS.iter().map(|kind| self.render_step(*kind, &settings, locked, cx)).collect();
        let review = self.render_agent(
            "review",
            "Review",
            &settings.check_agents.review,
            |s, choice| {
                s.check_agents.review = choice;
            },
            cx,
        );
        let tests = self.render_agent(
            "tests",
            "Tests",
            &settings.check_agents.tests,
            |s, choice| {
                s.check_agents.tests = choice;
            },
            cx,
        );
        let conflicts = self.render_agent(
            "conflicts",
            "Conflicts between stages",
            &settings.conflict_agent,
            |s, choice| {
                s.conflict_agent = choice;
            },
            cx,
        );
        let everywhere = |kind, choice| self.render_everywhere(&plan, kind, choice, cx);
        let agents = section("Who does what", cx)
            .gap_4()
            .child(
                v_flex()
                    .gap_2()
                    .child(review)
                    .children(everywhere(StepKind::Review, &settings.check_agents.review)),
            )
            .child(
                v_flex()
                    .gap_2()
                    .child(tests)
                    .children(everywhere(StepKind::Tests, &settings.check_agents.tests)),
            )
            .child(conflicts);
        let column = v_flex()
            .px_4()
            .py_3()
            .gap_6()
            .max_w(rems(44.))
            .children(about)
            .child(
                section("While it runs", cx)
                    .gap_3()
                    .child(row("At the same time", "How many stages run at once, at most.", parallel, cx))
                    .child(wait)
                    .children(tests_by),
            )
            .child(section("When every stage is done", cx).gap_3().children(steps))
            .when(!locked, |column| column.child(agents));
        let id = format!("bcode plan show {}", plan.id);
        view.child(detail_header(icon.into_any_element(), "About this plan", id, cx))
            .child(div().flex_1().min_h_0().child(scrolls("about-body", column)))
    }
}

//! The acceptance criteria of a plan. Before it starts, all of them are read
//! and corrected here at once, one row per criterion under its stage. Once
//! it runs, each stage and the end show what checked each one.

use bc_domain::plan::{evidence, listed};
use bc_proto::{
    Origin, Plan, PlanId, PlanStage, PlanStatus, Proof, Request, StageCriteria, StageId, StageKind, StageSpec,
};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{InputEvent, Textarea, TextareaState};
use gpui_kit::component::{ActiveTheme, Disableable, Icon, Sizable, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;

use super::stage::scrolls;
use crate::core::{Core, show_error};
use crate::flow_view::section;
use crate::model::plan;

/// The criteria of a plan as the core has them: the task stages, in order.
fn saved_of(plan: &Plan) -> Vec<StageCriteria> {
    let tasks = plan.spec.stages.iter().filter(|stage| stage.kind == StageKind::Task);
    tasks
        .map(|stage| StageCriteria {
            stage: stage.id.clone(),
            criteria: stage.criteria.iter().map(|text| one_line(text)).collect(),
        })
        .collect()
}

/// A criterion is one line, also when it was pasted in several.
fn one_line(text: &str) -> String {
    text.lines().map(str::trim).filter(|line| !line.is_empty()).collect::<Vec<_>>().join(" ")
}

struct StageRows {
    id: StageId,
    title: String,
    rows: Vec<Row>,
}

struct Row {
    key: u64,
    input: Entity<TextareaState>,
    _subscription: Subscription,
}

/// The sheet of a plan: what the user has typed, kept apart from what the core
/// has, so that a change of the plan does not replace what was typed.
pub struct CriteriaSheet {
    plan: PlanId,
    core: Entity<Core>,
    stages: Vec<StageRows>,
    /// What the core had when the rows were last made from it.
    saved: Vec<StageCriteria>,
    /// The plan changed while the user was typing: their text is kept.
    stale: bool,
    next: u64,
    saving: bool,
    error: Option<SharedString>,
    _subscription: Subscription,
}

impl CriteriaSheet {
    pub fn new(plan: &Plan, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let core = Core::global(cx);
        let subscription = cx.observe_in(&core, window, |this, _, window, cx| this.follow(window, cx));
        let mut this = Self {
            plan: plan.id.clone(),
            core,
            stages: vec![],
            saved: vec![],
            stale: false,
            next: 0,
            saving: false,
            error: None,
            _subscription: subscription,
        };
        this.reset(plan, window, cx);
        this
    }

    /// Makes the rows from the plan, and forgets what was typed.
    fn reset(&mut self, plan: &Plan, window: &mut Window, cx: &mut Context<Self>) {
        self.stages = plan
            .spec
            .stages
            .iter()
            .filter(|stage| stage.kind == StageKind::Task)
            .map(|stage| StageRows { id: stage.id.clone(), title: stage.title.clone(), rows: vec![] })
            .collect();
        self.saved = saved_of(plan);
        for stage in plan.spec.stages.iter().filter(|stage| stage.kind == StageKind::Task) {
            for text in &stage.criteria {
                self.push_row(&stage.id, text, None, window, cx);
            }
        }
        self.stale = false;
        self.error = None;
    }

    fn plan<'a>(&self, cx: &'a App) -> Option<&'a Plan> {
        self.core.read(cx).snapshot.plan(&self.plan)
    }

    /// Whether the plan has not started, so that its criteria can change.
    fn editable(&self, cx: &App) -> bool {
        self.plan(cx).is_some_and(|plan| plan.status == PlanStatus::Draft)
    }

    /// What is typed, without the empty rows.
    fn typed(&self, cx: &App) -> Vec<StageCriteria> {
        let text = |row: &Row| one_line(&row.input.read(cx).value());
        self.stages
            .iter()
            .map(|stage| StageCriteria {
                stage: stage.id.clone(),
                criteria: stage.rows.iter().map(text).filter(|text| !text.is_empty()).collect(),
            })
            .collect()
    }

    fn dirty(&self, cx: &App) -> bool {
        self.typed(cx) != self.saved
    }

    /// The core changed: the rows follow it, unless the user has typed.
    fn follow(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(plan) = self.plan(cx).cloned() else { return };
        if saved_of(&plan) == self.saved {
            return;
        }
        if self.dirty(cx) {
            self.saved = saved_of(&plan);
            self.stale = true;
            cx.notify();
        } else {
            self.reset(&plan, window, cx);
            cx.notify();
        }
    }

    fn push_row(
        &mut self,
        stage: &str,
        text: &str,
        after: Option<u64>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<u64> {
        let key = self.next;
        self.next += 1;
        let text = text.to_owned();
        let input = cx.new(|cx| {
            // A long criterion is read whole: it wraps, and Enter adds another one.
            TextareaState::new(window, cx).auto_grow(1, 6).submit_on_enter(true).default_value(text)
        });
        let stage_id = stage.to_owned();
        let subscription =
            cx.subscribe_in(&input, window, move |this, _, event: &InputEvent, window, cx| match event {
                InputEvent::PressEnter { .. } => {
                    if let Some(new) = this.push_row(&stage_id, "", Some(key), window, cx) {
                        this.focus(new, window, cx);
                    }
                }
                InputEvent::Change => {
                    this.error = None;
                    cx.notify();
                }
                _ => {}
            });
        let row = Row { key, input, _subscription: subscription };
        let stage = self.stages.iter_mut().find(|s| s.id == stage)?;
        match after.and_then(|after| stage.rows.iter().position(|row| row.key == after)) {
            Some(at) => stage.rows.insert(at + 1, row),
            None => stage.rows.push(row),
        }
        Some(key)
    }

    fn focus(&self, key: u64, window: &mut Window, cx: &mut Context<Self>) {
        let row = self.stages.iter().flat_map(|stage| &stage.rows).find(|row| row.key == key);
        if let Some(row) = row {
            let focus = row.input.read(cx).focus_handle(cx);
            window.focus(&focus, cx);
        }
    }

    fn remove(&mut self, key: u64, cx: &mut Context<Self>) {
        for stage in &mut self.stages {
            if let Some(at) = stage.rows.iter().position(|row| row.key == key) {
                stage.rows.remove(at);
                self.error = None;
                break;
            }
        }
        cx.notify();
    }

    fn add(&mut self, stage: &str, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(key) = self.push_row(stage, "", None, window, cx) {
            self.focus(key, window, cx);
        }
        cx.notify();
    }

    /// Starts the plan. With changes that are not saved, it saves them first,
    /// and starts only if they were saved.
    pub fn start(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.saving {
            return;
        }
        if !self.dirty(cx) {
            let request = Request::StartPlan { origin: Origin::default(), plan: self.plan.clone() };
            return Core::send(request, window, cx);
        }
        self.save(true, window, cx);
    }

    /// Saves the rows as the criteria of the plan. Only if `then_start`, and
    /// the save worked, the plan starts.
    fn save(&mut self, then_start: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.saving {
            return;
        }
        let stages = self.typed(cx);
        self.saving = true;
        self.error = None;
        let request = Request::SetCriteria {
            origin: Origin::default(),
            plan: self.plan.clone(),
            stages: stages.clone(),
        };
        let reply = Core::request(request, cx);
        let plan = self.plan.clone();
        cx.spawn_in(window, async move |this, cx| {
            let reply = reply.await;
            // Fails when it was closed.
            let _ = this.update_in(cx, |this, window, cx| {
                this.saving = false;
                match reply {
                    Ok(_) => {
                        this.saved = stages;
                        this.stale = false;
                        if then_start {
                            let origin = Origin::default();
                            Core::send(Request::StartPlan { origin, plan }, window, cx);
                        }
                    }
                    Err(error) => {
                        this.error = Some(format!("{error:#}").into());
                        if then_start {
                            show_error(&error, window, cx);
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn render_row(
        &self,
        stage: &StageRows,
        n: usize,
        row: &Row,
        editable: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        let (key, view) = (row.key, cx.entity().downgrade());
        let remove = Button::new(("remove-criterion", row.key))
            .ghost()
            .xsmall()
            .icon(IconName::Close)
            .tooltip("Remove this criterion")
            .disabled(!editable)
            .on_click(move |_, _, cx| {
                // Fails when it was closed.
                let _ = view.update(cx, |view, cx| view.remove(key, cx));
            });
        h_flex()
            .items_center()
            .gap_2()
            .child(
                div()
                    .w(rems(1.5))
                    .flex_shrink_0()
                    .text_right()
                    .text_sm()
                    .text_color(muted)
                    .child(format!("{n}")),
            )
            .child(
                div().id(format!("criterion-{}", row.key)).test_support().flex_1().min_w_0().child(
                    Textarea::new(&row.input)
                        .aria_label(format!("Criterion {n} of {}", stage.title))
                        .disabled(!editable),
                ),
            )
            .child(remove)
            .into_any_element()
    }

    fn render_stage(&self, stage: &StageRows, editable: bool, cx: &mut Context<Self>) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        let title = if stage.title.is_empty() { stage.id.clone() } else { stage.title.clone() };
        let rows: Vec<_> = stage
            .rows
            .iter()
            .enumerate()
            .map(|(at, row)| self.render_row(stage, at + 1, row, editable, cx))
            .collect();
        let none = stage.rows.is_empty().then(|| {
            div()
                .id(format!("stage-empty-{}", stage.id))
                .test_support()
                .text_sm()
                .text_color(muted)
                .child("No criteria: its checks run, but they don't know what must be true at the end.")
        });
        let add = {
            let (id, view) = (stage.id.clone(), cx.entity().downgrade());
            Button::new(format!("add-criterion-{}", stage.id))
                .ghost()
                .small()
                .icon(IconName::Plus)
                .label("Add criterion")
                .disabled(!editable)
                .on_click(move |_, window, cx| {
                    // Fails when it was closed.
                    let _ = view.update(cx, |view, cx| view.add(&id, window, cx));
                })
        };
        v_flex()
            .gap_2()
            .child(
                h_flex()
                    .items_baseline()
                    .gap_2()
                    .child(div().text_sm().font_weight(FontWeight::SEMIBOLD).child(title))
                    .child(div().text_xs().text_color(muted).child(stage.id.clone())),
            )
            .children(none)
            .children(rows)
            .when(editable, |column| column.child(h_flex().child(add)))
            .into_any_element()
    }
}

impl Render for CriteriaSheet {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (muted, danger, warning) = {
            let theme = cx.theme();
            (theme.muted_foreground, theme.danger, theme.warning)
        };
        let editable = self.editable(cx) && !self.saving;
        let dirty = self.dirty(cx);
        let count: usize = self.stages.iter().map(|stage| stage.rows.len()).sum();
        let without = self.stages.iter().filter(|stage| stage.rows.is_empty()).count();
        let summary = format!(
            "{} {}, {} without criteria",
            self.stages.len(),
            if self.stages.len() == 1 { "stage" } else { "stages" },
            without
        ) + &format!(" · {count} in all");
        let stale = self.stale.then(|| {
            div().text_sm().text_color(warning).child(
                "The plan changed while you were typing. Your text is kept; saving replaces its criteria.",
            )
        });
        let status = if !self.editable(cx) {
            "The plan has started: its criteria can no longer change."
        } else if dirty {
            "Not saved yet."
        } else {
            "Saved."
        };
        let view = cx.entity().downgrade();
        let save = Button::new("save-criteria")
            .small()
            .outline()
            .label("Save criteria")
            .disabled(!editable || !dirty)
            .on_click(move |_, window, cx| {
                // Fails when it was closed.
                let _ = view.update(cx, |view, cx| view.save(false, window, cx));
            });
        let stages: Vec<_> = self.stages.iter().map(|stage| self.render_stage(stage, editable, cx)).collect();
        let column = v_flex()
            .px_4()
            .py_4()
            .gap_6()
            .max_w(rems(44.))
            .child(
                v_flex()
                    .gap_1()
                    .child(section("Criteria of the stages", cx))
                    .child(div().text_xs().text_color(muted).child(
                        "Each criterion is a sentence about what the stage does, that someone can check. \
                         Enter adds one below; Save keeps them, and Start saves them before it starts.",
                    ))
                    .child(div().text_xs().text_color(muted).child(summary)),
            )
            .children(stale.map(|stale| div().id("criteria-stale").test_support().child(stale)))
            .children(stages)
            .child(
                h_flex()
                    .gap_3()
                    .items_center()
                    .child(save)
                    .child(div().text_xs().text_color(muted).child(status))
                    .children(self.error.clone().map(|error| {
                        div().id("criteria-error").test_support().text_xs().text_color(danger).child(error)
                    })),
            );
        div().size_full().child(scrolls("criteria-body", column))
    }
}

/// The name of the tab of the criteria of a stage: how many are met.
pub fn tab(spec: &StageSpec, stage: &PlanStage) -> SharedString {
    let all = listed(spec, Some(stage));
    let met = |proof: &Proof| matches!(proof, Proof::Tested { .. } | Proof::Reviewed { .. });
    let count = all.iter().filter(|(_, _, proof)| met(proof)).count();
    format!("Criteria {count}/{}", all.len()).into()
}

/// The criteria of a stage, each one with what checked it.
pub fn stage_list(spec: &StageSpec, stage: &PlanStage, cx: &App) -> AnyElement {
    let rows = listed(spec, Some(stage)).into_iter().map(|(number, text, proof)| {
        let id = format!("proof-{}-{number}-{}", spec.id, kind(&proof));
        proof_row(id, &text, &proof, cx)
    });
    scrolls("stage-criteria", v_flex().px_4().py_4().gap_3().max_w(rems(56.)).children(rows))
}

/// The criteria of every stage, the ones that nothing checked first, and how
/// many were checked by what.
pub fn end_section(plan: &Plan, cx: &App) -> Option<impl IntoElement + use<>> {
    let all: Vec<_> = plan
        .spec
        .stages
        .iter()
        .flat_map(|spec| {
            let stage = plan.stage(&spec.id);
            listed(spec, stage).into_iter().map(move |(number, text, proof)| (&*spec.id, number, text, proof))
        })
        .collect();
    if all.is_empty() {
        return None;
    }
    let count = |want: fn(&Proof) -> bool| all.iter().filter(|(_, _, _, proof)| want(proof)).count();
    let summary = format!(
        "{} tested, {} reviewed, {} not met, {} not checked",
        count(|p| matches!(p, Proof::Tested { .. })),
        count(|p| matches!(p, Proof::Reviewed { .. })),
        count(|p| matches!(p, Proof::Unmet { .. })),
        count(|p| matches!(p, Proof::Unverified)),
    );
    let rows = all.into_iter().map(|(stage, number, text, proof)| {
        let title = plan::title(plan, stage).to_owned();
        let id = format!("proof-{stage}-{number}-{}", kind(&proof));
        proof_row(id, &format!("{title}: {text}"), &proof, cx)
    });
    let theme = cx.theme();
    Some(
        section("Criteria", cx)
            .child(div().text_sm().text_color(theme.muted_foreground).child(summary))
            .children(rows),
    )
}

/// What checked a criterion, as the id of its row says it.
fn kind(proof: &Proof) -> &'static str {
    match proof {
        Proof::Tested { .. } => "tested",
        Proof::Reviewed { .. } => "reviewed",
        Proof::Unmet { .. } => "unmet",
        Proof::Unverified => "unverified",
    }
}

/// One criterion that ran: what checked it, and why.
fn proof_row(id: String, text: &str, proof: &Proof, cx: &App) -> AnyElement {
    let theme = cx.theme();
    let (icon, color) = match proof {
        Proof::Tested { .. } => (IconName::FlaskConical, theme.success),
        Proof::Reviewed { .. } => (IconName::ScanSearch, theme.info),
        Proof::Unmet { .. } => (IconName::CircleX, theme.danger),
        Proof::Unverified => (IconName::CircleDashed, theme.muted_foreground),
    };
    let label = match proof {
        Proof::Tested { .. } => "Tested",
        Proof::Reviewed { .. } => "Reviewed",
        Proof::Unmet { .. } => "Not met",
        Proof::Unverified => "Not checked",
    };
    let why = evidence(proof);
    let why = if why.is_empty() { String::new() } else { format!(": {why}") };
    div()
        .id(id)
        .test_support()
        .child(
            h_flex().items_start().gap_2().text_sm().child(Icon::new(icon).small().text_color(color)).child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(div().child(text.to_owned()))
                    .child(div().text_xs().text_color(color).child(format!("{label}{why}"))),
            ),
        )
        .into_any_element()
}

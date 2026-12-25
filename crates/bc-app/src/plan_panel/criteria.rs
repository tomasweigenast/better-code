//! The acceptance criteria of a plan: all of them in one sheet, read and
//! corrected before the plan starts, and what checked each one, where the
//! stage and the end of the plan show it.

use bc_domain::plan::{evidence, label, listed, parse_sheet, sheet};
use bc_proto::{Origin, Plan, PlanId, PlanStage, Proof, Request, StageSpec};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::Button;
use gpui_kit::component::input::{Textarea, TextareaState};
use gpui_kit::component::{ActiveTheme, Disableable, Icon, Sizable, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;

use crate::core::Core;
use crate::flow_view::section;
use crate::model::plan;

/// The sheet of a plan that has not started. It is saved as a whole.
pub struct CriteriaSheet {
    plan: PlanId,
    text: Entity<TextareaState>,
    saving: bool,
    error: Option<SharedString>,
}

impl CriteriaSheet {
    pub fn new(plan: &Plan, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let text = sheet(&plan.spec);
        let text = cx.new(|cx| {
            TextareaState::new(window, cx)
                .placeholder("## stage\n- a sentence that can be checked")
                .auto_grow(6, 24)
                .default_value(text)
        });
        Self { plan: plan.id.clone(), text, saving: false, error: None }
    }

    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.saving {
            return;
        }
        let text = self.text.read(cx).value().to_string();
        let stages = match parse_sheet(&text) {
            Ok(stages) => stages,
            Err(error) => {
                self.error = Some(format!("{error:#}").into());
                return cx.notify();
            }
        };
        (self.saving, self.error) = (true, None);
        let request = Request::SetCriteria { origin: Origin::default(), plan: self.plan.clone(), stages };
        let reply = Core::request(request, cx);
        cx.spawn_in(window, async move |this, cx| {
            let reply = reply.await;
            // Fails when it was closed.
            let _ = this.update_in(cx, |this, _, cx| {
                this.saving = false;
                if let Err(error) = reply {
                    this.error = Some(format!("{error:#}").into());
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
}

impl Render for CriteriaSheet {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let view = cx.entity().downgrade();
        let save = Button::new("save-criteria")
            .small()
            .outline()
            .label("Save criteria")
            .disabled(self.saving)
            .on_click(move |_, window, cx| {
                // Fails when it was closed.
                let _ = view.update(cx, |view, cx| view.save(window, cx));
            });
        let hint = "Read them all before you start. Under each `## <stage>` line, one `- ` line per criterion: \
                    a sentence about what the stage does, that someone can check.";
        v_flex()
            .gap_2()
            .child(div().text_xs().text_color(theme.muted_foreground).child(hint))
            .child(Textarea::new(&self.text).aria_label("Criteria of the stages").disabled(self.saving))
            .child(h_flex().gap_3().items_center().child(save).children(
                self.error.clone().map(|error| div().text_xs().text_color(theme.danger).child(error)),
            ))
    }
}

/// The criteria of a stage, each one with what checked it.
pub fn stage_section(spec: &StageSpec, stage: &PlanStage, cx: &App) -> Option<impl IntoElement + use<>> {
    if spec.criteria.is_empty() {
        return None;
    }
    let rows =
        listed(spec, Some(stage)).into_iter().map(|(number, text, proof)| row(number, &text, &proof, cx));
    Some(section("Criteria", cx).children(rows))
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
        let text = format!("{title}: {text}");
        row(number, &text, &proof, cx)
    });
    let theme = cx.theme();
    Some(
        section("Criteria", cx)
            .child(div().text_sm().text_color(theme.muted_foreground).child(summary))
            .children(rows),
    )
}

/// One criterion: what checked it, and why.
fn row(number: usize, text: &str, proof: &Proof, cx: &App) -> AnyElement {
    let theme = cx.theme();
    let (icon, color) = match proof {
        Proof::Tested { .. } => (IconName::FlaskConical, theme.success),
        Proof::Reviewed { .. } => (IconName::ScanSearch, theme.info),
        Proof::Unmet { .. } => (IconName::CircleX, theme.danger),
        Proof::Unverified => (IconName::CircleDashed, theme.muted_foreground),
    };
    let why = evidence(proof);
    h_flex()
        .items_start()
        .gap_2()
        .text_sm()
        .child(Icon::new(icon).small().text_color(color))
        .child(v_flex().flex_1().min_w_0().child(div().child(format!("{number}. {text}"))).child(
            div().text_xs().text_color(color).child(format!(
                "{}{}",
                label(proof),
                if why.is_empty() { String::new() } else { format!(": {why}") }
            )),
        ))
        .into_any_element()
}

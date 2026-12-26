//! The icon of a session's state. The shape tells the states apart; the
//! color and the motion only repeat it.

use std::time::Duration;

use bc_proto::{
    Agent, AgentStatus, Check, CheckState, Flow, Plan, PlanStatus, Session, SessionKind, Snapshot, Stage,
    StepState,
};
use gpui_kit::assets::IconName;
use gpui_kit::component::{ActiveTheme, Icon, Sizable};
use gpui_kit::*;

use crate::model::plan::{self, Doing};
use crate::model::{self, State, state};

/// Turns or beats at most this often: enough for something this small.
const FPS: f32 = 30.;

fn look(session: &Session, cx: &App) -> (IconName, Hsla) {
    let theme = cx.theme();
    match state(session) {
        State::Permission => (IconName::ShieldAlert, theme.warning),
        State::Waiting => (IconName::MessageCircle, theme.warning),
        State::Background => (IconName::CirclePause, theme.info),
        State::Working => (IconName::LoaderCircle, theme.info),
        State::Compacting => (IconName::FoldVertical, theme.info),
        State::Idle => (kind_icon(session.kind), theme.muted_foreground),
        State::Ended(0) => (IconName::CircleCheck, theme.muted_foreground),
        State::Ended(_) => (IconName::CircleX, theme.danger),
        State::Interrupted => (IconName::CirclePause, theme.muted_foreground),
    }
}

fn stage_look(stage: Stage, cx: &App) -> (IconName, Hsla) {
    let theme = cx.theme();
    match stage {
        Stage::Stopped => (IconName::CirclePause, theme.warning),
        Stage::AskChecks => (IconName::CircleQuestionMark, theme.warning),
        Stage::Approval => (IconName::GitCommitHorizontal, theme.warning),
        _ => (IconName::LoaderCircle, theme.info),
    }
}

/// For lists that are only open for a moment.
pub fn still_state_icon(session: &Session, flow: Option<&Flow>, cx: &App) -> Icon {
    let stage = model::flow::shown_stage(session, flow);
    let (name, color) = stage.map_or_else(|| look(session, cx), |stage| stage_look(stage, cx));
    Icon::new(name).small().text_color(color)
}

/// What the icon does for as long as the state lasts. The window moves it by
/// itself: nothing is rendered again, however long a session works.
fn motion(state: State) -> Option<TimedTransformation> {
    let scaled = |x, y| Transformation::scale(size(x, y));
    let motion = match state {
        State::Working => {
            TimedTransformation::rotation(Duration::from_millis(1100), Transformation::default())
        }
        State::Compacting => TimedTransformation::new(Duration::from_millis(1400))
            .to(scaled(1., 0.7))
            .with_easing(Easing::EaseInOut)
            .alternate(),
        // It blocks work that is half done.
        State::Permission => TimedTransformation::new(Duration::from_millis(2400))
            .to(scaled(1.2, 1.2))
            .with_easing(Easing::Heartbeat),
        _ => return None,
    };
    Some(motion.with_max_fps(FPS))
}

/// The icon, which also pops up when the state changes.
pub fn state_icon(session: &Session, flow: Option<&Flow>, cx: &App) -> AnyElement {
    if let Some(stage) = model::flow::shown_stage(session, flow) {
        return stage_icon(stage, cx).into_any_element();
    }
    let (name, color) = look(session, cx);
    let state = state(session);
    moving_icon(format!("{state:?}"), name, color, motion(state), cx).into_any_element()
}

pub fn stage_icon(stage: Stage, cx: &App) -> impl IntoElement + use<> {
    let (name, color) = stage_look(stage, cx);
    let motion = match stage {
        Stage::Stopped | Stage::AskChecks | Stage::Approval => None,
        _ => motion(State::Working),
    };
    moving_icon(format!("{stage:?}"), name, color, motion, cx)
}

pub fn check_icon(check: &Check, cx: &App) -> impl IntoElement + use<> {
    let theme = cx.theme();
    let (name, color) = match check.state {
        CheckState::Pending => (IconName::CircleDashed, theme.muted_foreground),
        CheckState::Running => (IconName::LoaderCircle, theme.info),
        CheckState::Passed => (IconName::CircleCheck, theme.success),
        CheckState::Failed => (IconName::CircleX, theme.danger),
        CheckState::Error => (IconName::TriangleAlert, theme.warning),
    };
    let motion = motion(State::Working).filter(|_| check.state == CheckState::Running);
    moving_icon(format!("{:?}", check.state), name, color, motion, cx)
}

fn doing_look(doing: &Doing, cx: &App) -> (IconName, Hsla) {
    let theme = cx.theme();
    match doing {
        Doing::Waiting(_) => (IconName::CircleDashed, theme.muted_foreground),
        Doing::Preparing => (IconName::LoaderCircle, theme.info),
        Doing::Working(stage) => stage_look(*stage, cx),
        Doing::Asking => (IconName::CircleQuestionMark, theme.warning),
        Doing::Permission => (IconName::ShieldAlert, theme.warning),
        Doing::Turn => (IconName::MessageCircle, theme.warning),
        Doing::Stalled => (IconName::TriangleAlert, theme.warning),
        Doing::Interrupted => (IconName::CirclePause, theme.warning),
        Doing::Done => (IconName::CircleCheck, theme.success),
        Doing::Failed => (IconName::CircleX, theme.danger),
        Doing::Blocked | Doing::Cancelled => (IconName::Ban, theme.muted_foreground),
    }
}

/// Of a stage of a plan.
pub fn doing_icon(doing: &Doing, cx: &App) -> impl IntoElement + use<> {
    let (name, color) = doing_look(doing, cx);
    let turns = match doing {
        Doing::Preparing => true,
        Doing::Working(stage) => !matches!(stage, Stage::Stopped | Stage::AskChecks | Stage::Approval),
        _ => false,
    };
    let motion = match doing {
        Doing::Asking | Doing::Permission | Doing::Turn | Doing::Stalled => motion(State::Permission),
        _ => motion(State::Working).filter(|_| turns),
    };
    moving_icon(name.path().to_string(), name, color, motion, cx)
}

/// Of a step of the end of a plan.
pub fn step_icon(state: StepState, cx: &App) -> impl IntoElement + use<> {
    let theme = cx.theme();
    let (name, color) = match state {
        StepState::Pending => (IconName::CircleDashed, theme.muted_foreground),
        StepState::Running => (IconName::LoaderCircle, theme.info),
        StepState::Done => (IconName::CircleCheck, theme.success),
        StepState::Failed => (IconName::CircleX, theme.danger),
    };
    let motion = motion(State::Working).filter(|_| state == StepState::Running);
    moving_icon(format!("{state:?}"), name, color, motion, cx)
}

fn plan_look(plan: &Plan, needs_user: bool, cx: &App) -> (IconName, Hsla) {
    let theme = cx.theme();
    match plan.status {
        PlanStatus::Draft => (IconName::CirclePlay, theme.warning),
        PlanStatus::Stopped => (IconName::CirclePause, theme.muted_foreground),
        PlanStatus::Done => (IconName::CircleCheck, theme.success),
        PlanStatus::Running | PlanStatus::Closing if needs_user => (IconName::TriangleAlert, theme.warning),
        PlanStatus::Running | PlanStatus::Closing => (IconName::LoaderCircle, theme.info),
    }
}

pub fn still_plan_icon(plan: &Plan, snapshot: &Snapshot, cx: &App) -> Icon {
    let (name, color) = plan_look(plan, plan::needs_user(snapshot, plan), cx);
    Icon::new(name).small().text_color(color)
}

pub fn plan_icon(plan: &Plan, snapshot: &Snapshot, cx: &App) -> impl IntoElement + use<> {
    known_plan_icon(plan, plan::needs_user(snapshot, plan), cx)
}

/// For who knows already whether the plan needs the user.
pub fn known_plan_icon(plan: &Plan, needs_user: bool, cx: &App) -> impl IntoElement + use<> {
    let (name, color) = plan_look(plan, needs_user, cx);
    let motion = motion(State::Working).filter(|_| name == IconName::LoaderCircle);
    moving_icon(name.path().to_string(), name, color, motion, cx)
}

fn agent_look(agent: &Agent, cx: &App) -> (IconName, Hsla) {
    let theme = cx.theme();
    match agent.status {
        AgentStatus::Running => (IconName::LoaderCircle, theme.info),
        AgentStatus::Stalled { .. } => (IconName::TriangleAlert, theme.warning),
        AgentStatus::Done => (IconName::CircleCheck, theme.muted_foreground),
        AgentStatus::Failed { .. } => (IconName::CircleX, theme.danger),
        AgentStatus::Stopped | AgentStatus::Interrupted => (IconName::CirclePause, theme.muted_foreground),
    }
}

pub fn still_agent_icon(agent: &Agent, cx: &App) -> Icon {
    let (name, color) = agent_look(agent, cx);
    Icon::new(name).small().text_color(color)
}

pub fn agent_icon(agent: &Agent, cx: &App) -> impl IntoElement + use<> {
    let (name, color) = agent_look(agent, cx);
    let motion = match agent.status {
        AgentStatus::Running => motion(State::Working),
        AgentStatus::Stalled { .. } => motion(State::Permission),
        _ => None,
    };
    moving_icon(crate::model::agent_state(agent).into(), name, color, motion, cx)
}

fn moving_icon(
    state: String,
    name: IconName,
    color: Hsla,
    motion: Option<TimedTransformation>,
    cx: &App,
) -> impl IntoElement + use<> {
    let icon = svg().path(name.path()).size_3p5().flex_shrink_0().text_color(color);
    let appear = Animation::new(cx.theme().motion_tokens().duration_slow).with_easing(ease_out_quint());
    icon.with_animation(SharedString::from(state), appear, move |icon, progress| {
        let icon = icon.opacity(progress);
        match motion {
            Some(motion) => icon.with_timed_transformation(motion),
            None => {
                let scale = 0.5 + progress / 2.;
                icon.with_transformation(Transformation::scale(size(scale, scale)))
            }
        }
    })
}

pub fn kind_icon(kind: SessionKind) -> IconName {
    match kind {
        SessionKind::Claude => IconName::Bot,
        SessionKind::Shell => IconName::SquareTerminal,
    }
}

//! What the work cost, in a tab: a total, the days, and what each part of the
//! work came to. The dollars are Claude Code's estimates, not a bill.

use bc_proto::{Millis, ProjectId, Reply, Request, Usage, UsageBy, UsageFilter, UsageReport, now};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonGroup, ButtonVariants};
use gpui_kit::component::chart::BarChart;
use gpui_kit::component::dock::{BasePanel, Panel, PanelEvent, PanelInfo, PanelState};
use gpui_kit::component::menu::{DropdownMenu, PopupMenuItem};
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::component::{ActiveTheme, Icon, Selectable, Sizable, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;
use serde_json::json;

use crate::core::Core;
use crate::model::usage as model;
use crate::workspace::Workspace;

pub const PANEL_NAME: &str = "usage";

const DAY: Millis = 86_400_000;

/// The periods that the view offers, in days; `None` is all of it.
const PERIODS: [(Option<i64>, &str); 4] =
    [(Some(7), "7 days"), (Some(30), "30 days"), (Some(90), "90 days"), (None, "All")];

/// The breakdowns that the table offers.
const BREAKDOWNS: [UsageBy; 7] = [
    UsageBy::Project,
    UsageBy::Plan,
    UsageBy::Task,
    UsageBy::Session,
    UsageBy::Role,
    UsageBy::Agent,
    UsageBy::Model,
];

/// What a request answered, or why it did not.
#[derive(Clone, Debug, PartialEq)]
enum Load {
    Waiting,
    Ready,
    Failed(String),
}

pub struct UsagePanel {
    core: Entity<Core>,
    focus: FocusHandle,
    /// Days back from now, `None` for all of it.
    period: Option<i64>,
    project: Option<ProjectId>,
    by: UsageBy,
    /// The days, oldest first, for the chart.
    days: UsageReport,
    /// What the table is about.
    rows: UsageReport,
    load: Load,
    /// The request whose answer is wanted; older answers are dropped.
    seq: u64,
    _subscriptions: Vec<Subscription>,
}

impl UsagePanel {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let core = Core::global(cx);
        let focus = cx.focus_handle();
        let subscriptions = vec![
            cx.observe(&core, |this, core, cx| {
                // A project that went away is no longer a filter.
                let gone = this.project.is_some_and(|id| core.read(cx).snapshot.project(id).is_none());
                if gone {
                    this.project = None;
                }
                cx.notify();
            }),
            cx.on_focus_in(&focus, window, |_, window, cx| {
                let panel = cx.entity_id().into();
                Workspace::defer(window, cx, move |workspace, _, cx| workspace.set_current(panel, cx));
            }),
        ];
        let mut this = Self {
            core,
            focus,
            period: Some(30),
            project: None,
            by: UsageBy::Project,
            days: UsageReport::default(),
            rows: UsageReport::default(),
            load: Load::Waiting,
            seq: 0,
            _subscriptions: subscriptions,
        };
        this.load(cx);
        this
    }

    fn filter(&self) -> UsageFilter {
        let since = self.period.map(|days| now() - days * DAY);
        UsageFilter { project: self.project, plan: None, since, until: None }
    }

    /// Fetches the days and the breakdown for the period and the project.
    fn load(&mut self, cx: &mut Context<Self>) {
        self.seq += 1;
        let seq = self.seq;
        self.load = Load::Waiting;
        cx.notify();
        let days = Core::request(Request::Usage { filter: self.filter(), by: UsageBy::Day }, cx);
        let rows = Core::request(Request::Usage { filter: self.filter(), by: self.by }, cx);
        cx.spawn(async move |this, cx| {
            let (days, rows) = (days.await, rows.await);
            // Fails when the panel was closed: nobody is waiting for it.
            let _ = this.update(cx, |this, cx| {
                if this.seq != seq {
                    return;
                }
                match (days, rows) {
                    (Ok(Reply::Usage(days)), Ok(Reply::Usage(rows))) => {
                        this.days = days;
                        this.rows = rows;
                        this.load = Load::Ready;
                    }
                    (Err(e), _) | (_, Err(e)) => this.load = Load::Failed(format!("{e:#}")),
                    _ => this.load = Load::Failed("The core answered something else.".into()),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn set_period(&mut self, period: Option<i64>, cx: &mut Context<Self>) {
        self.period = period;
        self.load(cx);
    }

    fn set_project(&mut self, project: Option<ProjectId>, cx: &mut Context<Self>) {
        self.project = project;
        self.load(cx);
    }

    fn set_by(&mut self, by: UsageBy, cx: &mut Context<Self>) {
        self.by = by;
        self.load(cx);
    }

    fn render_filters(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let periods = PERIODS.map(|(days, label)| {
            Button::new(SharedString::from(format!("period-{label}")))
                .small()
                .label(label)
                .selected(self.period == days)
                .on_click(cx.listener(move |this, _, _, cx| this.set_period(days, cx)))
        });
        let project_label = match self.project.and_then(|id| self.core.read(cx).snapshot.project(id)) {
            Some(project) => format!("Project: {}", project.name),
            None => "All projects".into(),
        };
        let projects = self.core.read(cx).snapshot.projects.clone();
        let entity = cx.entity().downgrade();
        let project_menu = Button::new("usage-project").small().outline().label(project_label).dropdown_menu(
            move |menu, _, _| {
                let entity = entity.clone();
                let choose = move |project: Option<ProjectId>| {
                    let entity = entity.clone();
                    move |_: &gpui_kit::ClickEvent, _: &mut Window, cx: &mut App| {
                        let _ = entity.update(cx, |this, cx| this.set_project(project, cx));
                    }
                };
                let menu = menu.item(PopupMenuItem::new("All projects").on_click(choose(None)));
                projects.iter().fold(menu, |menu, project| {
                    menu.item(PopupMenuItem::new(project.name.clone()).on_click(choose(Some(project.id))))
                })
            },
        );
        h_flex()
            .gap_2()
            .flex_wrap()
            .child(ButtonGroup::new("usage-period").outline().small().children(periods))
            .child(project_menu)
    }

    fn render_total(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let muted = cx.theme().muted_foreground;
        let total = self.rows.total;
        let tokens = model::tokens_text(&total).unwrap_or_default();
        let without = model::unknown_text(&total);
        v_flex()
            .gap_1()
            .child(div().text_xs().text_color(muted).child(period_name(self.period)))
            .child(
                h_flex()
                    .gap_3()
                    .items_baseline()
                    .child(
                        div()
                            .id("usage-cost")
                            .test_support()
                            .text_2xl()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(model::dollars_text(&total)),
                    )
                    .when(!tokens.is_empty(), |row| {
                        row.child(div().text_sm().text_color(muted).child(tokens))
                    })
                    .when_some(without, |row, text| {
                        row.child(
                            div().id("usage-no-data").test_support().text_sm().text_color(muted).child(text),
                        )
                    }),
            )
            .child(
                div().text_xs().text_color(muted).child("Dollars are Claude Code’s estimates, not a bill."),
            )
    }

    /// The days that have a cost, as bars. A day that nobody reported has no
    /// bar at all: it is not a bar of $0.
    fn render_days(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let muted = cx.theme().muted_foreground;
        let days: Vec<DayBar> = self
            .days
            .rows
            .iter()
            .filter_map(|row| {
                let cost = row.usage.cost?;
                Some(DayBar {
                    label: short_day(row.key.as_deref()),
                    dollars: cost.dollars(),
                    usage: row.usage,
                })
            })
            .collect();
        if days.is_empty() {
            return div().text_sm().text_color(muted).child("No day has a cost to show.").into_any_element();
        }
        let chart = BarChart::new(days)
            .band(|day: &DayBar| day.label.clone())
            .value(|day: &DayBar| day.dollars)
            .label_axis(true)
            .value_axis(true)
            .id("usage-days")
            .tooltip_title(|day: &DayBar| day.label.clone().into())
            .tooltip_value(|day: &DayBar, _| model::cost_text(&day.usage).into());
        div().h_40().w_full().child(chart).into_any_element()
    }

    fn render_table(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let muted = cx.theme().muted_foreground;
        let breakdown = BREAKDOWNS.map(|by| {
            Button::new(SharedString::from(format!("by-{by:?}")))
                .small()
                .ghost()
                .label(model::by_name(by))
                .selected(self.by == by)
                .on_click(cx.listener(move |this, _, _, cx| this.set_by(by, cx)))
        });
        let rows = self.rows.rows.iter().map(|row| {
            let tokens = model::tokens_text(&row.usage).unwrap_or_else(|| "–".into());
            h_flex()
                .gap_3()
                .px_2()
                .py_1()
                .text_sm()
                .child(div().flex_1().min_w_0().truncate().child(row.label.clone()))
                .child(div().w_56().text_right().whitespace_nowrap().child(model::cost_text(&row.usage)))
                .child(div().w_32().text_right().text_color(muted).child(tokens))
        });
        let empty = self.rows.rows.is_empty().then(|| {
            div().px_2().py_3().text_sm().text_color(muted).child(
                if self.period.is_none() && self.project.is_none() {
                    "No work has been recorded yet."
                } else {
                    "No work in this period."
                },
            )
        });
        v_flex()
            .gap_2()
            .child(
                h_flex()
                    .gap_2()
                    .flex_wrap()
                    .child(ButtonGroup::new("usage-by").ghost().small().children(breakdown)),
            )
            .child(v_flex().gap_px().children(rows).children(empty))
    }

    fn render_body(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        match &self.load {
            Load::Waiting if self.rows.rows.is_empty() => div()
                .text_sm()
                .text_color(cx.theme().muted_foreground)
                .child("Loading the costs…")
                .into_any_element(),
            Load::Failed(error) => div()
                .text_sm()
                .text_color(cx.theme().danger)
                .child(format!("Couldn’t load the costs: {error}"))
                .into_any_element(),
            _ => v_flex()
                .gap_6()
                .child(self.render_total(cx))
                .child(self.render_days(cx))
                .child(self.render_table(cx))
                .into_any_element(),
        }
    }
}

/// One day with a cost, for the chart.
#[derive(Clone)]
struct DayBar {
    label: String,
    dollars: f64,
    usage: Usage,
}

/// `2026-12-23` as `Dec 23`; anything else as it is.
fn short_day(key: Option<&str>) -> String {
    let Some(key) = key else { return "–".into() };
    let mut parts = key.split('-');
    let (Some(_), Some(month), Some(day)) = (parts.next(), parts.next(), parts.next()) else {
        return key.into();
    };
    const MONTHS: [&str; 12] =
        ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
    match (month.parse::<usize>().ok().and_then(|m| MONTHS.get(m.checked_sub(1)?)), day.parse::<u32>()) {
        (Some(month), Ok(day)) => format!("{month} {day}"),
        _ => key.into(),
    }
}

fn period_name(period: Option<i64>) -> String {
    match period {
        Some(days) => format!("The last {days} days"),
        None => "All of the work".into(),
    }
}

impl BasePanel for UsagePanel {
    fn panel_name(&self) -> &'static str {
        PANEL_NAME
    }

    fn dump(&self, _: &App) -> PanelState {
        PanelState { info: PanelInfo::panel(json!({})), ..PanelState::new(PANEL_NAME) }
    }
}

impl Panel for UsagePanel {
    fn title(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        h_flex()
            .gap_2()
            .text_sm()
            .child(Icon::new(IconName::CircleDollarSign).small().text_color(cx.theme().muted_foreground))
            .child("Usage")
    }

    fn inner_padding(&self, _: &App) -> bool {
        false
    }
}

impl EventEmitter<PanelEvent> for UsagePanel {}

impl Focusable for UsagePanel {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for UsagePanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        v_flex()
            .size_full()
            .min_h_0()
            .bg(cx.theme().background)
            .child(
                v_flex()
                    .gap_3()
                    .p_4()
                    .border_b_1()
                    .border_color(cx.theme().border)
                    .child(self.render_filters(cx)),
            )
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scrollbar()
                    .child(v_flex().p_4().gap_6().child(self.render_body(cx))),
            )
    }
}

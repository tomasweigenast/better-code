//! Changes a stage that is not running.

use std::collections::BTreeMap;
use std::rc::Rc;

use bc_domain::plan::ancestors;
use bc_proto::{
    AgentChoice, CommitSpec, Executor, OnDone, Origin, Plan, PlanRef, Request, StageKind, StageSpec, Step,
    TestsBy,
};
use gpui_kit::component::button::{Button, ButtonGroup, ButtonVariants};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Input, InputState, Textarea, TextareaState};
use gpui_kit::component::{ActiveTheme, Disableable, Selectable, Sizable, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;

use super::stage::scrolls;
use crate::core::Core;
use crate::flow_view::named;
use crate::model::plan;
use crate::workflow_form::{ChecksForm, choosers};

type OnClose = Rc<dyn Fn(&mut Window, &mut App)>;

pub struct StageForm {
    work: PlanRef,
    core: Entity<Core>,
    /// With what was chosen. What is written is in the fields.
    stage: StageSpec,
    title: Entity<InputState>,
    prompt: Entity<TextareaState>,
    message: Entity<TextareaState>,
    /// The folders of the project, each one with its own commit message.
    folders: Vec<Folder>,
    /// The ones of this stage, if they are not the usual ones.
    checks: Option<Entity<ChecksForm>>,
    saving: bool,
    error: Option<SharedString>,
    close: OnClose,
}

struct Folder {
    alias: String,
    primary: bool,
    is_repo: bool,
    message: Entity<TextareaState>,
}

impl StageForm {
    pub fn new(
        work: PlanRef,
        close: impl Fn(&mut Window, &mut App) + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let core = Core::global(cx);
        let snapshot = &core.read(cx).snapshot;
        let plan = snapshot.plan(&work.plan);
        let stage = plan.and_then(|plan| plan.spec.stage(work.stage.as_deref()?)).cloned();
        let stage = stage.unwrap_or_default();
        let project = plan.and_then(|plan| snapshot.project(plan.project));
        let folders = project.map(|project| project.folders.clone()).unwrap_or_default();
        let folders = folders
            .into_iter()
            .map(|folder| {
                let same = |(alias, _): &(&String, &String)| alias.eq_ignore_ascii_case(&folder.alias);
                let own = stage.commit.messages.iter().find(same).map(|(_, message)| message.clone());
                Folder {
                    message: lines(&own.unwrap_or_default(), "The same as above", 1, window, cx),
                    alias: folder.alias,
                    primary: folder.primary,
                    is_repo: folder.repo.is_some(),
                }
            })
            .collect();
        let title =
            cx.new(|cx| InputState::new(window, cx).placeholder("Name").default_value(stage.title.clone()));
        title.update(cx, |title, cx| title.focus(window, cx));
        let message = stage.commit.message.clone().unwrap_or_default();
        let checks = stage.options.checks.clone().map(|checks| cx.new(|cx| ChecksForm::draft(checks, cx)));
        Self {
            title,
            prompt: lines(&stage.prompt, "What it has to do", 6, window, cx),
            message: lines(&message, "Proposed when it is done", 1, window, cx),
            folders,
            checks,
            work,
            core,
            stage,
            saving: false,
            error: None,
            close: Rc::new(close),
        }
    }

    fn plan<'a>(&self, cx: &'a App) -> Option<&'a Plan> {
        self.core.read(cx).snapshot.plan(&self.work.plan)
    }

    fn change(&mut self, cx: &mut Context<Self>, change: impl FnOnce(&mut StageSpec)) {
        change(&mut self.stage);
        cx.notify();
    }

    /// Whether the stage works in a folder. Without any, it is the primary one.
    fn has_folder(&self, folder: &Folder) -> bool {
        match self.stage.folders.is_empty() {
            true => folder.primary && self.stage.kind == StageKind::Task,
            false => self.stage.folders.iter().any(|alias| alias.eq_ignore_ascii_case(&folder.alias)),
        }
    }

    fn set_folder(&mut self, alias: &str, on: bool, cx: &mut Context<Self>) {
        let mut chosen: Vec<_> =
            self.folders.iter().filter(|f| self.has_folder(f)).map(|f| f.alias.clone()).collect();
        chosen.retain(|other| other != alias);
        if on {
            chosen.push(alias.to_owned());
        }
        // In the order of the project.
        let order = self.folders.iter().map(|folder| &folder.alias);
        self.stage.folders = order.filter(|alias| chosen.contains(alias)).cloned().collect();
        cx.notify();
    }

    /// What is in the form.
    fn spec(&self, cx: &App) -> StageSpec {
        let text = |text: &Entity<TextareaState>| text.read(cx).value().trim().to_owned();
        let messages: BTreeMap<_, _> = self
            .folders
            .iter()
            .filter(|folder| self.has_folder(folder))
            .map(|folder| (folder.alias.clone(), text(&folder.message)))
            .filter(|(_, message)| !message.is_empty())
            .collect();
        let mut stage = self.stage.clone();
        stage.title = self.title.read(cx).value().trim().to_owned();
        stage.prompt = text(&self.prompt);
        stage.commit = CommitSpec { message: Some(text(&self.message)).filter(|m| !m.is_empty()), messages };
        stage.options.checks = self.checks.as_ref().map(|checks| checks.read(cx).checks(cx));
        stage
    }

    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.saving {
            return;
        }
        if self.checks.as_ref().is_some_and(|checks| checks.read(cx).is_editing()) {
            self.error = Some("Save or cancel the check that you are writing first".into());
            return cx.notify();
        }
        (self.saving, self.error) = (true, None);
        let request = Request::EditStage {
            origin: Origin::default(),
            plan: self.work.plan.clone(),
            stage: Box::new(self.spec(cx)),
        };
        let reply = Core::request(request, cx);
        cx.spawn_in(window, async move |this, cx| {
            let reply = reply.await;
            // Fails when it was closed.
            let _ = this.update_in(cx, |this, window, cx| {
                this.saving = false;
                match reply {
                    Ok(_) => {
                        let close = this.close.clone();
                        window.defer(cx, move |window, cx| close(window, cx));
                    }
                    Err(e) => this.error = Some(format!("{e:#}").into()),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn render_folders(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let folders = self.folders.iter().map(|folder| {
            let alias = folder.alias.clone();
            let label = match folder.is_repo {
                true => alias.clone(),
                false => format!("{alias} (without git, read only)"),
            };
            Checkbox::new(named("folder", &alias))
                .checked(self.has_folder(folder))
                .label(label)
                .disabled(self.saving)
                .on_change(cx.listener(move |this, on: &bool, _, cx| this.set_folder(&alias, *on, cx)))
                .into_any_element()
        });
        folders.collect()
    }

    /// The stages that can go before this one: not the ones that wait for it.
    fn render_after(&self, plan: &Plan, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let id = &self.stage.id;
        let can = |other: &&StageSpec| other.id != *id && !ancestors(&plan.spec, &other.id).contains(id);
        let others = plan.spec.stages.iter().filter(can).map(|other| {
            let of = other.id.clone();
            Checkbox::new(named("after", &other.id))
                .checked(self.stage.depends_on.contains(&other.id))
                .label(plan::title(plan, &other.id).to_owned())
                .disabled(self.saving)
                .on_change(cx.listener(move |this, on: &bool, _, cx| {
                    let (of, on) = (of.clone(), *on);
                    this.change(cx, |stage| {
                        stage.depends_on.retain(|id| *id != of);
                        if on {
                            stage.depends_on.push(of);
                        }
                    });
                }))
                .into_any_element()
        });
        others.collect()
    }

    fn render_agent(&self, plan: &Plan, cx: &mut Context<Self>) -> AnyElement {
        let executor = self.stage.options.executor.or(plan.spec.defaults.executor).unwrap_or_default();
        let choices = [(Executor::Session, "A session"), (Executor::Headless, "An agent")];
        let kinds = ButtonGroup::new("executor").outline().small().disabled(self.saving).children(
            choices.map(|(kind, label)| {
                Button::new(SharedString::from(format!("executor-{kind:?}").to_lowercase()))
                    .label(label)
                    .selected(kind == executor)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.change(cx, |stage| {
                            stage.options.executor = Some(kind);
                            // A session is always of Claude.
                            if kind == Executor::Session {
                                stage.options.agent.backend = Some("claude".into());
                            }
                        });
                    }))
            }),
        );
        let form = cx.entity().downgrade();
        let choose = move |choice: AgentChoice, _: &mut Window, cx: &mut App| {
            // Fails when it was closed.
            let _ = form.update(cx, |form, cx| {
                form.change(cx, |stage| {
                    let other = choice.backend.as_deref().is_some_and(|name| name != "claude");
                    if other {
                        stage.options.executor = Some(Executor::Headless);
                    }
                    stage.options.agent = choice;
                });
            });
        };
        let agent = match self.stage.options.agent == AgentChoice::default() {
            true => &plan.spec.defaults.agent,
            false => &self.stage.options.agent,
        };
        v_flex()
            .gap_3()
            .child(h_flex().child(kinds))
            .child(h_flex().flex_wrap().items_start().gap_3().children(choosers(
                "stage-agent",
                agent,
                true,
                Rc::new(choose),
                cx,
            )))
            .into_any_element()
    }

    fn render_done(&self, plan: &Plan, cx: &mut Context<Self>) -> AnyElement {
        let done = self.stage.options.on_done.or(plan.spec.defaults.on_done).unwrap_or_default();
        let choices =
            [(OnDone::Auto, "Go on if the checks find nothing"), (OnDone::Ask, "Wait for my approval")];
        ButtonGroup::new("on-done")
            .outline()
            .small()
            .disabled(self.saving)
            .children(choices.map(|(choice, label)| {
                Button::new(SharedString::from(format!("done-{choice:?}").to_lowercase()))
                    .label(label)
                    .selected(choice == done)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.change(cx, |stage| stage.options.on_done = Some(choice));
                    }))
            }))
            .into_any_element()
    }

    /// The checks that a stage without its own ones runs.
    fn usual_checks(&self, plan: &Plan, cx: &App) -> Vec<Vec<Step>> {
        let config = self.core.read(cx).config(plan.project);
        let usual = config.map(|config| config.checks.clone()).unwrap_or_default();
        plan.spec.defaults.checks.clone().unwrap_or(usual)
    }

    fn render_checks(&self, plan: &Plan, cx: &mut Context<Self>) -> AnyElement {
        let own = self.checks.is_some();
        let usual = self.usual_checks(plan, cx);
        let kinds = [(false, "usual-checks", "The usual ones"), (true, "own-checks", "Its own")];
        let kinds = kinds.map(|(kind, id, label)| {
            let usual = usual.clone();
            Button::new(id).label(label).selected(kind == own).on_click(cx.listener(move |this, _, _, cx| {
                if this.checks.is_some() != kind {
                    let usual = usual.clone();
                    this.checks = kind.then(|| cx.new(|cx| ChecksForm::draft(usual, cx)));
                    cx.notify();
                }
            }))
        });
        let kinds = ButtonGroup::new("checks-of").outline().small().disabled(self.saving).children(kinds);
        v_flex().gap_3().child(h_flex().child(kinds)).children(self.checks.clone()).into_any_element()
    }

    /// Only with the tests check: who writes them. A stage that does not say it
    /// has what the plan says, and it keeps its own choice only if it differs.
    fn render_tests_by(&self, plan: &Plan, cx: &mut Context<Self>) -> Option<AnyElement> {
        let checks = match &self.checks {
            Some(checks) => checks.read(cx).checks(cx),
            None => self.usual_checks(plan, cx),
        };
        if !plan::has_tests(&checks) {
            return None;
        }
        let inherited = plan.spec.defaults.tests_by.unwrap_or_default();
        let own = self.stage.options.tests_by;
        let chosen = own.unwrap_or(inherited);
        let choices = [TestsBy::Check, TestsBy::Implementer];
        let group = ButtonGroup::new("tests-by").outline().small().disabled(self.saving).children(
            choices.map(|choice| {
                Button::new(SharedString::from(format!("tests-by-{choice:?}").to_lowercase()))
                    .label(plan::tests_by_name(choice))
                    .selected(choice == chosen)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.change(cx, |stage| {
                            stage.options.tests_by = (choice != inherited).then_some(choice);
                        });
                    }))
            }),
        );
        let inherits = own.is_none().then(|| {
            let text = format!("From the plan: {}", plan::tests_by_name(inherited));
            div().text_xs().text_color(cx.theme().muted_foreground).child(text)
        });
        Some(v_flex().gap_2().child(h_flex().child(group)).children(inherits).into_any_element())
    }

    /// Only with several repositories there is something to tell apart.
    fn render_messages(&self, cx: &App) -> Vec<Div> {
        let chosen: Vec<_> = self.folders.iter().filter(|folder| self.has_folder(folder)).collect();
        let all = Textarea::new(&self.message).aria_label("Commit message").disabled(self.saving);
        let mut fields = vec![field("Commit message", None, all, cx)];
        if chosen.len() > 1 {
            fields.extend(chosen.into_iter().map(|folder| {
                let label = format!("Only in {}", folder.alias);
                let text = Textarea::new(&folder.message).aria_label(label.clone()).disabled(self.saving);
                field(label, None, text, cx)
            }));
        }
        fields
    }
}

fn lines(
    text: &str,
    hint: &str,
    rows: usize,
    window: &mut Window,
    cx: &mut Context<StageForm>,
) -> Entity<TextareaState> {
    let (text, hint) = (text.to_owned(), hint.to_owned());
    cx.new(|cx| TextareaState::new(window, cx).placeholder(hint).auto_grow(rows, 18).default_value(text))
}

fn field(
    label: impl Into<SharedString>,
    help: Option<&'static str>,
    control: impl IntoElement,
    cx: &App,
) -> Div {
    let muted = cx.theme().muted_foreground;
    v_flex()
        .gap_1p5()
        .child(div().text_sm().font_weight(FontWeight::MEDIUM).child(label.into()))
        .children(help.map(|help| div().text_xs().text_color(muted).child(help)))
        .child(control)
}

impl Render for StageForm {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(plan) = self.plan(cx).cloned() else { return v_flex() };
        let task = self.stage.kind == StageKind::Task;
        let list = |rows: Vec<AnyElement>| v_flex().gap_2().children(rows);
        let title = Input::new(&self.title).id("stage-title").aria_label("Name").disabled(self.saving);
        let mut fields = vec![field("Name", None, title, cx)];
        if task {
            let prompt = Textarea::new(&self.prompt).aria_label("What to do").disabled(self.saving);
            let prompt = div().id("stage-prompt").test_support().child(prompt);
            fields.push(field("What to do", None, prompt, cx));
        }
        let folders = self.render_folders(cx);
        fields.push(field("Works in", Some("It can only read the other ones."), list(folders), cx));
        let after = self.render_after(&plan, cx);
        if !after.is_empty() {
            fields.push(field("After", Some("It starts with the work of these stages."), list(after), cx));
        }
        if task {
            let agent = self.render_agent(&plan, cx);
            fields.push(field("Done by", None, agent, cx));
        }
        let checks = self.render_checks(&plan, cx);
        fields.push(field("Checks", None, checks, cx));
        if task && let Some(tests) = self.render_tests_by(&plan, cx) {
            fields.push(field("Who writes the tests", None, tests, cx));
        }
        if task {
            let done = self.render_done(&plan, cx);
            fields.push(field("When it is ready", None, h_flex().child(done), cx));
            fields.extend(self.render_messages(cx));
        }
        let theme = cx.theme();
        let error = self.error.clone().map(|error| {
            let line = div().id("stage-form-error").test_support().aria_label(error.clone());
            line.text_sm().text_color(theme.danger).child(error)
        });
        let close = self.close.clone();
        let footer = v_flex()
            .flex_shrink_0()
            .gap_2()
            .px_4()
            .py_3()
            .border_t_1()
            .border_color(theme.border)
            .bg(theme.sidebar)
            .children(error)
            .child(
                h_flex()
                    .gap_2()
                    .child(
                        Button::new("save-stage")
                            .small()
                            .primary()
                            .label("Save")
                            .loading(self.saving)
                            .disabled(self.saving)
                            .on_click(cx.listener(|this, _, window, cx| this.save(window, cx))),
                    )
                    .child(
                        Button::new("cancel-stage")
                            .small()
                            .ghost()
                            .label("Cancel")
                            .disabled(self.saving)
                            .on_click(move |_, window, cx| close(window, cx)),
                    ),
            );
        let column = v_flex().px_4().py_3().gap_5().max_w(rems(44.)).children(fields);
        v_flex()
            .size_full()
            .child(div().flex_1().min_h_0().child(scrolls("stage-form", column)))
            .child(footer)
    }
}

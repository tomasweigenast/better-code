//! The settings of what happens with the work in a project.

use std::rc::Rc;

use bc_proto::{AgentChoice, BackendInfo, MessagesBy, Project, ProjectConfig, ProjectId, Step, StepKind};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonGroup, ButtonVariants};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Input, InputEvent, InputState, Textarea, TextareaState};
use gpui_kit::component::menu::{DropdownMenu, PopupMenu, PopupMenuItem};
use gpui_kit::component::notification::Notification;
use gpui_kit::component::setting::{SettingGroup, SettingItem, SettingPage};
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{ActiveTheme, Disableable, Icon, Selectable, Sizable, WindowExt, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;

use crate::core::Core;
use crate::model::checks::{self, Checks};
use crate::motion;
use crate::settings_panel::row;

pub fn page(project: &Project, config: &ProjectConfig, checks: Entity<ChecksForm>) -> SettingPage {
    let id = project.id;
    let (approve, limits, care) = (approval(id, config), rounds(id, config), care(id, config));
    let messages = messages(id, config);
    let keywords = ["checks", "review", "tests", "agents"];
    let checks = SettingItem::render(move |_, _, _| checks.clone()).keywords(keywords);
    SettingPage::new(project.name.clone())
        .icon(IconName::Workflow)
        .description(
            "When a session says that it finished, other agents check what it did, and you approve it \
             before anything is committed.",
        )
        .group(SettingGroup::new().title("Checks").item(checks).item(limits))
        .group(SettingGroup::new().title("Approval").items(approve))
        .group(SettingGroup::new().title("Commit messages").items(messages))
        .group(SettingGroup::new().title("Care").items(care))
}

/// Changes the settings and shows the error if the core refuses them.
fn set(project: ProjectId, window: &mut Window, cx: &mut App, change: impl FnOnce(&mut ProjectConfig)) {
    let reply = Core::configure(project, change, cx);
    window
        .spawn(cx, async move |cx| {
            if let Ok(Err(e)) = reply.recv().await {
                // Fails when the window was closed.
                let _ = cx.update(|window, cx| window.push_notification(Notification::error(e), cx));
            }
        })
        .detach();
}

fn switch(
    project: ProjectId,
    name: &'static str,
    title: &'static str,
    on: bool,
    change: fn(&mut ProjectConfig, bool),
) -> SettingItem {
    row(title, move |_, _| {
        Switch::new(SharedString::from(format!("{name}-{project}")))
            .checked(on)
            .accessibility_label(title)
            .on_change(move |on, window, cx| set(project, window, cx, |config| change(config, *on)))
    })
}

/// One of several amounts.
fn amount(
    project: ProjectId,
    name: &'static str,
    title: &'static str,
    options: Vec<(Option<usize>, String)>,
    current: Option<usize>,
    change: fn(&mut ProjectConfig, Option<usize>),
) -> SettingItem {
    row(title, move |_, _| {
        let shown = options.iter().find(|(value, _)| *value == current);
        let shown = shown.map_or_else(String::new, |(_, label)| label.clone());
        let options = options.clone();
        Button::new(SharedString::from(format!("{name}-{project}")))
            .small()
            .outline()
            .accessibility_label(format!("{title}: {shown}"))
            .label(shown)
            .dropdown_caret(true)
            .dropdown_menu_with_anchor(Anchor::TopRight, move |menu, _, _| {
                options.iter().fold(menu, |menu, (value, label)| {
                    let value = *value;
                    let item = PopupMenuItem::new(label.clone()).checked(value == current);
                    menu.item(item.on_click(move |_, window, cx| {
                        set(project, window, cx, |config| change(config, value));
                    }))
                })
            })
    })
}

fn rounds(id: ProjectId, config: &ProjectConfig) -> SettingItem {
    let current = Some(config.max_rounds as usize);
    let options = checks::with_current(&[0, 1, 2, 3, 5], current).into_iter().map(|n| {
        let label = match n {
            0 => "Never".into(),
            1 => "Once".into(),
            n => format!("{n} times"),
        };
        (Some(n), label)
    });
    amount(id, "max-rounds", "Send findings back", options.collect(), current, |config, rounds| {
        config.max_rounds = rounds.unwrap_or_default() as u32;
    })
    .description("How often the session fixes what the checks find before it goes to you.")
}

fn approval(id: ProjectId, config: &ProjectConfig) -> Vec<SettingItem> {
    vec![
        switch(id, "auto-approve", "Approve automatically", config.auto_approve, |c, on| c.auto_approve = on)
            .description("Goes on without asking when the checks looked at everything and found nothing."),
        switch(id, "commit", "Commit", config.commit, |c, on| c.commit = on)
            .description("In every repository with changes, with the message that you approved."),
        switch(id, "clear", "Clear the conversation", config.clear, |c, on| c.clear = on)
            .description("The session starts the next task without the last one in its context."),
        switch(id, "next", "Take the next task", config.next, |c, on| c.next = on)
            .description("The session goes on with the queue by itself."),
    ]
}

const AUTHORS: [(MessagesBy, &str, &str); 3] = [
    (MessagesBy::Agent, "agent", "An agent"),
    (MessagesBy::Session, "session", "The session"),
    (MessagesBy::User, "user", "You"),
];

fn messages(id: ProjectId, config: &ProjectConfig) -> Vec<SettingItem> {
    let (by, off, writer) = (config.messages, !config.commit, config.writer.clone());
    let author = row("Who proposes them", move |_, _| {
        let choices = AUTHORS.map(|(author, name, label)| {
            Button::new(SharedString::from(format!("messages-{name}-{id}")))
                .label(label)
                .selected(author == by)
                .disabled(off)
                .on_click(move |_, window, cx| set(id, window, cx, |config| config.messages = author))
        });
        ButtonGroup::new("messages").outline().small().children(choices)
    })
    .description(match (off, by) {
        (true, _) => "Nothing is committed in this project.",
        (_, MessagesBy::Agent) => {
            "It gets the task and the changes, cut if they are long. You can edit what it writes."
        }
        (_, MessagesBy::Session) => {
            "The one that did the work, which knows why. You can edit what it writes."
        }
        (_, MessagesBy::User) => "Nobody proposes one: you write them when you approve.",
    });
    let agent = row("Who that agent is", move |_, cx| {
        let change = move |choice: AgentChoice, window: &mut Window, cx: &mut App| {
            set(id, window, cx, |config| config.writer = choice);
        };
        h_flex().gap_3().children(choosers("messages", &writer, false, Rc::new(change), cx))
    })
    .description("By default, a small and fast model of Claude.");
    let has_agent = !off && by == MessagesBy::Agent;
    [author].into_iter().chain(has_agent.then_some(agent)).collect()
}

fn care(id: ProjectId, config: &ProjectConfig) -> Vec<SettingItem> {
    let read = checks::with_current(&[200, 350, 500, 1000, 2000], config.read_guard).into_iter();
    let read = read.map(|n| (Some(n), format!("{n} lines"))).chain([(None, "Off".into())]);
    let compact = config.compact_above.map(usize::from);
    let full = checks::with_current(&[30, 40, 50, 60, 70, 80], compact).into_iter();
    let full = full.map(|n| (Some(n), format!("{n}% full"))).chain([(None, "Off".into())]);
    vec![
        switch(id, "guard", "Keep agents out of commits", config.guard, |c, on| c.guard = on)
            .description("Refuses commits whose message, branch or files tell that an AI was there."),
        amount(id, "read-guard", "Longest file to read whole", read.collect(), config.read_guard, |c, n| {
            c.read_guard = n;
        })
        .description("Of longer ones, sessions read only the parts that they need."),
        amount(id, "compact-above", "Compact while checking", full.collect(), compact, |c, n| {
            c.compact_above = n.and_then(|n| u8::try_from(n).ok());
        })
        .description("Shortens the conversation when its context is fuller than this."),
    ]
}

/// Where the checks are, which are saved as they change.
enum Of {
    Project(ProjectId),
    /// Only here, until whoever has the form takes them.
    Draft(Checks),
}

/// Some checks, in the order in which they run.
pub struct ChecksForm {
    of: Of,
    editing: Option<StepForm>,
    _subscription: Subscription,
}

/// A step that is being changed or added.
struct StepForm {
    /// Its name until now. None if it is new.
    of: Option<String>,
    step: Step,
    name: Entity<InputState>,
    prompt: Entity<TextareaState>,
    saving: bool,
    error: Option<SharedString>,
    _subscriptions: Vec<Subscription>,
}

impl StepForm {
    /// What is in the form. Only the custom ones have a prompt.
    fn step(&self, cx: &App) -> Step {
        let custom = self.step.kind == StepKind::Custom;
        Step {
            name: self.name.read(cx).value().trim().into(),
            prompt: if custom { self.prompt.read(cx).value().trim().into() } else { String::new() },
            edits: custom && self.step.edits,
            ..self.step.clone()
        }
    }

    fn is_complete(&self, cx: &App) -> bool {
        let step = self.step(cx);
        !step.name.is_empty() && (step.kind != StepKind::Custom || !step.prompt.is_empty())
    }
}

fn kind_icon(kind: StepKind) -> IconName {
    match kind {
        StepKind::Review => IconName::SearchCheck,
        StepKind::Tests => IconName::FlaskConical,
        StepKind::Custom => IconName::Bot,
    }
}

const KINDS: [(StepKind, &str); 3] =
    [(StepKind::Review, "Review"), (StepKind::Tests, "Tests"), (StepKind::Custom, "Custom")];

impl ChecksForm {
    pub fn new(project: ProjectId, cx: &mut Context<Self>) -> Self {
        Self::of(Of::Project(project), cx)
    }

    /// Of something that is not saved until the user says it.
    pub fn draft(checks: Checks, cx: &mut Context<Self>) -> Self {
        Self::of(Of::Draft(checks), cx)
    }

    fn of(of: Of, cx: &mut Context<Self>) -> Self {
        let _subscription = cx.observe(&Core::global(cx), |_, _, cx| cx.notify());
        Self { of, editing: None, _subscription }
    }

    pub fn checks(&self, cx: &App) -> Checks {
        match &self.of {
            Of::Draft(checks) => checks.clone(),
            Of::Project(project) => {
                let core = Core::global(cx);
                core.read(cx).config(*project).map(|config| config.checks.clone()).unwrap_or_default()
            }
        }
    }

    /// Whether a check is half written.
    pub fn is_editing(&self) -> bool {
        self.editing.is_some()
    }

    /// Changes them right away, not through the form of one.
    fn arrange(&mut self, change: impl FnOnce(&mut Checks), window: &mut Window, cx: &mut Context<Self>) {
        match &mut self.of {
            Of::Draft(checks) => change(checks),
            Of::Project(project) => set(*project, window, cx, |config| change(&mut config.checks)),
        }
        cx.notify();
    }

    fn edit(&mut self, of: Option<String>, step: Step, window: &mut Window, cx: &mut Context<Self>) {
        let name =
            cx.new(|cx| InputState::new(window, cx).placeholder("Name").default_value(step.name.clone()));
        let hint = "What it should check, e.g. “Run cargo clippy and report every warning”";
        let prompt = cx.new(|cx| {
            TextareaState::new(window, cx)
                .placeholder(hint)
                .auto_grow(3, 12)
                .default_value(step.prompt.clone())
        });
        let changed = |event: &InputEvent| matches!(event, InputEvent::Change);
        let subscriptions = vec![
            cx.subscribe(&name, move |_, _, event, cx| {
                if changed(event) {
                    cx.notify()
                }
            }),
            cx.subscribe(&prompt, move |_, _, event, cx| {
                if changed(event) {
                    cx.notify()
                }
            }),
        ];
        name.update(cx, |name, cx| name.focus(window, cx));
        let _subscriptions = subscriptions;
        self.editing = Some(StepForm { of, step, name, prompt, saving: false, error: None, _subscriptions });
        cx.notify();
    }

    fn change(&mut self, cx: &mut Context<Self>, change: impl FnOnce(&mut Step)) {
        if let Some(form) = &mut self.editing {
            change(&mut form.step);
            cx.notify();
        }
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        let Some(form) = self.editing.as_ref().filter(|form| !form.saving && form.is_complete(cx)) else {
            return;
        };
        let (of, step) = (form.of.clone(), form.step(cx));
        let project = match &mut self.of {
            Of::Project(project) => *project,
            Of::Draft(checks) => {
                let others = checks::find(checks, &step.name).is_some();
                if others && of.as_ref() != Some(&step.name) {
                    let error = format!("There is already a check called “{}”", step.name);
                    if let Some(form) = &mut self.editing {
                        form.error = Some(error.into());
                    }
                } else {
                    checks::set(checks, of.as_deref(), step);
                    self.editing = None;
                }
                return cx.notify();
            }
        };
        let reply =
            Core::configure(project, |config| checks::set(&mut config.checks, of.as_deref(), step), cx);
        if let Some(form) = &mut self.editing {
            (form.saving, form.error) = (true, None);
        }
        cx.spawn(async move |this, cx| {
            let reply = reply.recv().await;
            // Fails when the settings were closed.
            let _ = this.update(cx, |this, cx| {
                match (reply, &mut this.editing) {
                    (Ok(Err(e)), Some(form)) => (form.saving, form.error) = (false, Some(e.into())),
                    _ => this.editing = None,
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn step_menu(menu: PopupMenu, step: &Step, form: WeakEntity<Self>, cx: &App) -> PopupMenu {
        let Some(this) = form.upgrade() else { return menu };
        let all = this.read(cx).checks(cx);
        let Some((group, _)) = checks::find(&all, &step.name) else { return menu };
        let alone = all[group].len() == 1;
        let last = group + 1 == all.len();
        let run = |label: &'static str, change: fn(&mut Checks, &str)| {
            let (name, form) = (step.name.clone(), form.clone());
            PopupMenuItem::new(label).on_click(move |_, window, cx| {
                // Fails when the settings were closed.
                let _ = form.update(cx, |form, cx| form.arrange(|all| change(all, &name), window, cx));
            })
        };
        let edit = PopupMenuItem::new("Edit").on_click({
            let (step, form) = (step.clone(), form.clone());
            move |_, window, cx| {
                // Fails when the settings were closed.
                let _ =
                    form.update(cx, |form, cx| form.edit(Some(step.name.clone()), step.clone(), window, cx));
            }
        });
        menu.item(edit)
            .separator()
            .item(run("Run earlier", checks::earlier).disabled(alone && group == 0))
            .item(run("Run later", checks::later).disabled(alone && last))
            .item(run("Run together with the one before", checks::join).disabled(group == 0))
            .separator()
            .item(run("Remove", checks::remove).danger())
    }

    fn render_step(&self, step: &Step, cx: &mut Context<Self>) -> AnyElement {
        let of = Some(&step.name);
        if let Some(form) = self.editing.as_ref().filter(|form| form.of.as_ref() == of) {
            return self.render_form(form, cx).into_any_element();
        }
        let muted = cx.theme().muted_foreground;
        let what = match step.kind {
            StepKind::Custom => step.prompt.lines().next().unwrap_or_default().to_owned(),
            kind => checks::kind(kind).into(),
        };
        let mut who = checks::choice(&step.choice);
        if step.edits {
            who.push_str(" · may edit files");
        }
        let (form, for_menu) = (cx.entity().downgrade(), step.clone());
        h_flex()
            .id(SharedString::from(format!("step-{}", step.name)))
            .test_support()
            .gap_3()
            .px_3()
            .py_2()
            .child(Icon::new(kind_icon(step.kind)).small().flex_shrink_0().text_color(muted))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(div().text_sm().font_weight(FontWeight::MEDIUM).child(step.name.clone()))
                    .child(div().truncate().text_xs().text_color(muted).child(what)),
            )
            .child(div().flex_shrink_0().text_xs().text_color(muted).child(who))
            .child(
                Button::new(SharedString::from(format!("step-menu-{}", step.name)))
                    .ghost()
                    .small()
                    .icon(IconName::Ellipsis)
                    .tooltip("Options of this check")
                    .dropdown_menu_with_anchor(Anchor::TopRight, move |menu, _, cx| {
                        Self::step_menu(menu, &for_menu, form.clone(), cx)
                    }),
            )
            .into_any_element()
    }

    fn render_form(&self, form: &StepForm, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let theme = cx.theme();
        let (step, saving) = (&form.step, form.saving);
        let field = |label: &'static str, control: AnyElement| {
            v_flex()
                .gap_1()
                .child(div().text_xs().text_color(theme.muted_foreground).child(label))
                .child(control)
        };
        let listener = cx.entity().downgrade();
        let kinds = ButtonGroup::new("step-kind").outline().small().children(KINDS.map(|(kind, label)| {
            let form = listener.clone();
            Button::new(SharedString::from(format!("kind-{}", label.to_lowercase())))
                .label(label)
                .selected(step.kind == kind)
                .on_click(move |_, _, cx| {
                    // Fails when the settings were closed.
                    let _ = form.update(cx, |form, cx| form.change(cx, |step| step.kind = kind));
                })
        }));
        let choose = move |choice: AgentChoice, _: &mut Window, cx: &mut App| {
            // Fails when the settings were closed.
            let _ = listener.update(cx, |form, cx| form.change(cx, |step| step.choice = choice));
        };
        let custom = step.kind == StepKind::Custom;
        let prompt = custom.then(|| {
            let text = Textarea::new(&form.prompt).aria_label("Prompt").disabled(saving);
            field("Prompt", div().id("step-prompt").test_support().child(text).into_any_element())
        });
        let edits = custom.then(|| {
            Checkbox::new("step-edits")
                .checked(step.edits)
                .label("May edit files")
                .disabled(saving)
                .on_change(cx.listener(|this, on: &bool, _, cx| {
                    let on = *on;
                    this.change(cx, |step| step.edits = on);
                }))
        });
        let kind = (!custom)
            .then(|| div().text_xs().text_color(theme.muted_foreground).child(checks::kind(step.kind)));
        let error = form.error.clone().map(|error| {
            let line = div().id("step-error").test_support().aria_label(error.clone());
            line.text_sm().text_color(theme.danger).child(error)
        });
        let name = Input::new(&form.name).id("step-name").aria_label("Name").small().disabled(saving);
        v_flex()
            .p_3()
            .gap_3()
            .child(
                h_flex()
                    .items_start()
                    .flex_wrap()
                    .gap_3()
                    .child(field("Name", div().w(rems(14.)).child(name).into_any_element()))
                    .child(field("Kind", kinds.into_any_element())),
            )
            .children(kind)
            .children(prompt)
            .children(edits)
            .child(h_flex().items_start().flex_wrap().gap_3().children(choosers(
                "step",
                &step.choice,
                true,
                Rc::new(choose),
                cx,
            )))
            .children(error)
            .child(
                h_flex()
                    .gap_2()
                    .child(
                        Button::new("save-step")
                            .small()
                            .primary()
                            .label(if form.of.is_some() { "Save" } else { "Add check" })
                            .loading(saving)
                            .disabled(saving || !form.is_complete(cx))
                            .on_click(cx.listener(|this, _, _, cx| this.save(cx))),
                    )
                    .child(Button::new("cancel-step").small().ghost().label("Cancel").on_click(cx.listener(
                        |this, _, _, cx| {
                            this.editing = None;
                            cx.notify();
                        },
                    ))),
            )
    }
}

/// Gets the whole choice, with what changed.
pub type OnChoice = Rc<dyn Fn(AgentChoice, &mut Window, &mut App)>;

/// Who does something: which agent, with which model and how much it thinks.
/// `usual` is whether what it does uses the defaults of the agent, to name them.
pub fn choosers(
    id: &'static str,
    choice: &AgentChoice,
    usual: bool,
    on_change: OnChoice,
    cx: &App,
) -> Vec<Div> {
    let core = Core::global(cx);
    let backends = core.read(cx).backends.clone();
    let muted = cx.theme().muted_foreground;
    let chosen = |name: &Option<String>| -> Option<BackendInfo> {
        let name = name.as_deref().unwrap_or("claude");
        backends.iter().find(|backend| backend.name == name).cloned()
    };
    let chooser = |label: &'static str,
                   options: Vec<String>,
                   default: Option<String>,
                   current: Option<String>,
                   change: fn(&mut AgentChoice, Option<String>)| {
        let default = default.map_or_else(|| "Default".to_owned(), |name| format!("Default ({name})"));
        let shown = current.clone().unwrap_or_else(|| default.clone());
        // One that is not among the usual ones is still the one it has.
        let missing = current.clone().filter(|current| !options.contains(current));
        let options: Vec<_> = options.into_iter().chain(missing).collect();
        let (on_change, choice) = (on_change.clone(), choice.clone());
        let button = Button::new(SharedString::from(format!("{id}-{}", label.to_lowercase())))
            .small()
            .outline()
            .accessibility_label(format!("{label}: {shown}"))
            .label(shown)
            .dropdown_caret(true)
            .dropdown_menu(move |menu, _, _| {
                let option = |label: String, value: Option<String>| {
                    let (on_change, choice) = (on_change.clone(), choice.clone());
                    PopupMenuItem::new(label).checked(value == current).on_click(move |_, window, cx| {
                        let mut choice = choice.clone();
                        change(&mut choice, value.clone());
                        on_change(choice, window, cx);
                    })
                };
                let menu = menu.item(option(default.clone(), None)).separator();
                options.iter().fold(menu, |menu, name| menu.item(option(name.clone(), Some(name.clone()))))
            });
        v_flex().gap_1().child(div().text_xs().text_color(muted).child(label)).child(button)
    };
    let names = backends.iter().map(|backend| backend.name.clone()).collect();
    let agent = chooser("Agent", names, Some("claude".into()), choice.backend.clone(), |choice, name| {
        // The models of one are not the ones of another.
        *choice = AgentChoice { backend: name, ..AgentChoice::default() };
    });
    let info = chosen(&choice.backend);
    let (models, model) = info.clone().map(|i| (i.models, i.default_model)).unwrap_or_default();
    let (efforts, effort) = info.map(|i| (i.efforts, i.default_effort)).unwrap_or_default();
    let (model, effort) = (model.filter(|_| usual), effort.filter(|_| usual));
    let mut all = vec![agent];
    if !models.is_empty() || choice.model.is_some() {
        all.push(chooser("Model", models, model, choice.model.clone(), |choice, name| choice.model = name));
    }
    if !efforts.is_empty() || choice.effort.is_some() {
        all.push(chooser("Effort", efforts, effort, choice.effort.clone(), |choice, name| {
            choice.effort = name
        }));
    }
    all
}

impl Render for ChecksForm {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let checks = self.checks(cx);
        let theme = cx.theme();
        let (muted, border, radius) = (theme.muted_foreground, theme.border, theme.radius_lg);
        let framed = || v_flex().rounded(radius).border_1().border_color(border).overflow_hidden();
        let mut list = v_flex().text_color(theme.foreground);
        for (ix, group) in checks.iter().enumerate() {
            if ix > 0 {
                let then = h_flex()
                    .h_7()
                    .justify_center()
                    .gap_1()
                    .text_xs()
                    .text_color(muted)
                    .child(Icon::new(IconName::ArrowDown).xsmall())
                    .child("then");
                list = list.child(then);
            }
            let together = (group.len() > 1).then(|| {
                div()
                    .px_3()
                    .py_1()
                    .border_b_1()
                    .border_color(border)
                    .text_xs()
                    .text_color(muted)
                    .child("At the same time")
            });
            let steps: Vec<_> = group.iter().map(|step| self.render_step(step, cx)).collect();
            list = list.child(framed().children(together).children(steps));
        }
        if checks.is_empty() {
            let none = match self.of {
                Of::Project(_) => "Nothing is checked: what a session finishes goes straight to you.",
                Of::Draft(_) => "Nothing is checked.",
            };
            list = list.child(framed().child(div().p_3().text_sm().text_color(muted).child(none)));
        }
        let new = self.editing.as_ref().filter(|form| form.of.is_none());
        let new = new.map(|form| framed().child(self.render_form(form, cx)));
        let new = new.map(|form| motion::fade_in("new-step", form, cx));
        let adding = new.is_some();
        let form = cx.entity().downgrade();
        let add = Button::new(match self.of {
            Of::Project(project) => ElementId::from(("add-check", project as u64)),
            Of::Draft(_) => "add-check".into(),
        })
        .small()
        .icon(IconName::Plus)
        .label("Add a check")
        .dropdown_caret(true)
        .dropdown_menu(move |menu, _, _| {
            KINDS.iter().fold(menu, |menu, (kind, label)| {
                let (form, kind) = (form.clone(), *kind);
                let item = PopupMenuItem::new(*label).icon(kind_icon(kind));
                menu.item(item.on_click(move |_, window, cx| {
                    // Fails when the settings were closed.
                    let _ = form.update(cx, |form, cx| {
                        let name = checks::free_name(&form.checks(cx), kind);
                        form.edit(None, Step { name, ..Step::new(kind) }, window, cx);
                    });
                }))
            })
        });
        v_flex().gap_3().child(list).children(new).when(!adding, |view| view.child(h_flex().child(add)))
    }
}

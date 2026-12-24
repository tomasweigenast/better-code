//! The themes and the icons.

use std::borrow::Cow;
use std::rc::Rc;

use bc_proto::{Reply, Request};
use bc_term::Palette;
use gpui_kit::assets::{Assets, icon_assets};
use gpui_kit::component::{ActiveTheme, Theme, ThemeConfig, ThemeMode};
use gpui_kit::*;
use serde::{Deserialize, Serialize};

use crate::core::Core;

/// These match [`Palette::DARK`] and [`Palette::LIGHT`], so that terminals and
/// the UI are one surface.
const DARK: &str = include_str!("theme_dark.json");
const LIGHT: &str = include_str!("theme_light.json");

/// Where the core keeps the choice.
const KEY: &str = "appearance";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Choice {
    /// What the system uses, also when it changes.
    #[default]
    System,
    Light,
    Dark,
}

struct Appearance {
    choice: Choice,
    system: ThemeMode,
    /// The core does not know the choice, which was made here.
    unsaved: bool,
    /// Whether the saved choice was read, or replaced by one made here.
    known: bool,
    /// The connection that was told about the colors.
    epoch: usize,
    /// Tells the core. One at a time, so that the last change wins.
    telling: Option<Task<()>>,
}

impl Global for Appearance {}

pub fn init(cx: &mut App) {
    let load =
        |text| Rc::new(serde_json::from_str::<ThemeConfig>(text).expect("the built-in theme is valid"));
    Theme::update(cx, |theme| {
        theme.dark_theme = load(DARK);
        theme.light_theme = load(LIGHT);
    });
    let system = cx.window_appearance().into();
    cx.set_global(Appearance {
        choice: Choice::System,
        system,
        unsaved: false,
        known: false,
        epoch: 0,
        telling: None,
    });
    apply(cx);
}

/// Reads the choice from the core and tells it the colors, on every connection.
pub fn follow_core(core: &Entity<Core>, cx: &mut App) {
    cx.observe(core, |core, cx| {
        let epoch = core.read(cx).epoch;
        if std::mem::replace(&mut cx.global_mut::<Appearance>().epoch, epoch) != epoch {
            tell(cx);
        }
    })
    .detach();
}

pub fn choice(cx: &App) -> Choice {
    cx.global::<Appearance>().choice
}

/// The colors of terminals.
pub fn palette(cx: &App) -> &'static Palette {
    if cx.theme().is_dark() { &Palette::DARK } else { &Palette::LIGHT }
}

pub fn choose(choice: Choice, cx: &mut App) {
    let state = cx.global_mut::<Appearance>();
    (state.choice, state.unsaved, state.known) = (choice, true, true);
    apply(cx);
    tell(cx);
}

pub fn system_changed(appearance: WindowAppearance, cx: &mut App) {
    let system = appearance.into();
    if std::mem::replace(&mut cx.global_mut::<Appearance>().system, system) != system {
        apply(cx);
        tell(cx);
    }
}

fn apply(cx: &mut App) {
    let state = cx.global::<Appearance>();
    let mode = match state.choice {
        Choice::System => state.system,
        Choice::Light => ThemeMode::Light,
        Choice::Dark => ThemeMode::Dark,
    };
    Theme::change(mode, None, cx);
}

fn tell(cx: &mut App) {
    // Before the first connection there is nobody to tell.
    if cx.global::<Appearance>().epoch == 0 || cx.global::<Appearance>().telling.is_some() {
        return;
    }
    let task = cx.spawn(async move |cx| {
        // If it fails, the next connection tries again.
        let _ = keep_told(cx).await;
        cx.update(|cx| cx.global_mut::<Appearance>().telling = None);
    });
    cx.global_mut::<Appearance>().telling = Some(task);
}

async fn keep_told(cx: &mut AsyncApp) -> Result<()> {
    if !cx.update(|cx| cx.global::<Appearance>().known) {
        let saved = cx.update(|cx| Core::request(Request::GetUi { key: KEY.into() }, cx)).await?;
        cx.update(|cx| {
            let state = cx.global_mut::<Appearance>();
            if !std::mem::replace(&mut state.known, true)
                && let Reply::Value(Some(saved)) = saved
            {
                // One of another version counts as none.
                state.choice = serde_json::from_value(saved).unwrap_or_default();
                apply(cx);
            }
        });
    }
    let mut told = None;
    loop {
        let (choice, dark, unsaved) = cx.update(|cx| {
            let dark = cx.theme().is_dark();
            let state = cx.global::<Appearance>();
            (state.choice, dark, state.unsaved)
        });
        if told != Some(dark) {
            cx.update(|cx| Core::request(Request::SetColors { dark }, cx)).await?;
            told = Some(dark);
        } else if unsaved {
            let save = Request::SetUi { key: KEY.into(), value: serde_json::to_value(choice)? };
            cx.update(|cx| Core::request(save, cx)).await?;
            cx.update(|cx| {
                let state = cx.global_mut::<Appearance>();
                state.unsaved = state.choice != choice;
            });
        } else {
            return Ok(());
        }
    }
}

icon_assets!(
    AppIcons,
    [
        CircleDashed,
        CircleDollarSign,
        CirclePause,
        CirclePlay,
        BookOpen,
        CircleQuestionMark,
        FlaskConical,
        FoldVertical,
        Folder,
        FolderPlus,
        GitBranch,
        GitCommitHorizontal,
        GitMerge,
        GitPullRequest,
        GripVertical,
        Keyboard,
        ListTodo,
        MessageCircle,
        Monitor,
        Palette,
        Pencil,
        Pin,
        RefreshCw,
        ScanSearch,
        SearchCheck,
        ShieldAlert,
        SlidersHorizontal,
        SquarePlus,
        Unplug,
        Workflow
    ]
);

/// The icons of the components plus the ones only this app uses.
pub struct AppAssets;

impl AssetSource for AppAssets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        match AppIcons.load(path)? {
            Some(bytes) => Ok(Some(bytes)),
            None => Assets.load(path),
        }
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        let mut paths = Assets.list(path)?;
        paths.extend(AppIcons.list(path)?);
        Ok(paths)
    }
}

#[cfg(test)]
mod tests {
    use bc_term::Rgb;
    use serde_json::Value;

    use super::{AppAssets, AssetSource, DARK, LIGHT, Palette};

    fn colors(theme: &str) -> Value {
        serde_json::from_str::<Value>(theme).unwrap()["colors"].take()
    }

    fn color(colors: &Value, name: &str) -> Rgb {
        let text = colors[name].as_str().unwrap_or_else(|| panic!("no {name}"));
        Rgb::hex(u32::from_str_radix(&text[1..7], 16).unwrap())
    }

    #[test]
    fn terminals_and_the_window_are_one_surface() {
        for (theme, palette) in [(DARK, Palette::DARK), (LIGHT, Palette::LIGHT)] {
            let colors = colors(theme);
            assert_eq!(color(&colors, "background"), palette.background);
            assert_eq!(color(&colors, "foreground"), palette.foreground);
        }
    }

    #[test]
    fn both_themes_set_the_same_colors() {
        let names = |theme| colors(theme).as_object().unwrap().keys().cloned().collect::<Vec<_>>();
        assert_eq!(names(DARK), names(LIGHT));
    }

    #[test]
    fn text_can_be_read_in_both_themes() {
        for theme in [DARK, LIGHT] {
            let colors = colors(theme);
            let check = |text: &str, behind: &str| {
                let contrast = color(&colors, text).contrast(color(&colors, behind));
                assert!(contrast >= 4.5, "{text} on {behind}: {contrast}");
            };
            for name in ["muted", "accent", "popover", "primary", "secondary", "button.danger", "sidebar"] {
                check(&format!("{name}.foreground"), &format!("{name}.background"));
            }
            for name in ["warning", "success", "info"] {
                check(&format!("{name}.foreground"), &format!("{name}.background"));
            }
            check("muted.foreground", "background");
            check("muted.foreground", "sidebar.background");
            check("sidebar.accent.foreground", "sidebar.accent.background");
            check("tab.foreground", "tab_bar.background");
            check("tab.active.foreground", "tab.active.background");
            for name in ["red", "green", "yellow", "blue", "magenta", "cyan"] {
                check(&format!("base.{name}"), "background");
                check(&format!("base.{name}"), "sidebar.background");
            }
        }
    }

    /// An icon that is not in the assets is only seen as a hole.
    #[test]
    fn every_icon_is_included() {
        let mut names = std::collections::BTreeSet::new();
        let mut folders = vec![std::path::PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/src"))];
        while let Some(folder) = folders.pop() {
            for entry in std::fs::read_dir(folder).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    folders.push(path);
                    continue;
                }
                let text = std::fs::read_to_string(&path).unwrap_or_default();
                let uses = text.split("IconName::").skip(1);
                names.extend(
                    uses.map(|rest| rest.chars().take_while(char::is_ascii_alphanumeric).collect::<String>()),
                );
            }
        }
        names.retain(|name| !name.is_empty());
        assert!(names.len() > 10, "{names:?}");
        for name in names {
            let mut path = String::new();
            for c in name.chars() {
                if c.is_ascii_uppercase() && !path.is_empty() {
                    path.push('-');
                }
                path.push(c.to_ascii_lowercase());
            }
            let icon = AppAssets.load(&format!("icons/{path}.svg")).ok().flatten();
            assert!(icon.is_some(), "{name}");
        }
    }
}

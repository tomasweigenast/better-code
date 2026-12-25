//! Names of branches, folders and projects inside a text, easy to find at a
//! glance.

use std::ops::Range;

use bc_proto::{Plan, RepoChanges};
use gpui_kit::base::SelectableText;
use gpui_kit::component::ActiveTheme;
use gpui_kit::*;

/// Where the names are in a text, as whole words: `main` is not in `main.rs`
/// nor in `feat/main`.
fn spots(text: &str, names: &[&str]) -> Vec<Range<usize>> {
    let part = |c: char| c.is_alphanumeric() || matches!(c, '_' | '-' | '/');
    let whole = |spot: &Range<usize>| {
        let mut after = text[spot.end..].chars();
        let goes_on = match after.next() {
            Some('.') => after.next().is_some_and(char::is_alphanumeric),
            next => next.is_some_and(part),
        };
        !goes_on && !text[..spot.start].chars().next_back().is_some_and(|c| part(c) || c == '.')
    };
    let names = names.iter().filter(|name| !name.is_empty());
    let found = names.flat_map(|name| text.match_indices(name).map(|(at, name)| at..at + name.len()));
    let mut found: Vec<_> = found.filter(whole).collect();
    // The longest one, if a name starts with another.
    found.sort_by_key(|spot| (spot.start, std::cmp::Reverse(spot.end)));
    let mut end = 0;
    found.retain(|spot| {
        let free = spot.start >= end;
        if free {
            end = spot.end;
        }
        free
    });
    found
}

/// How these names are shown in a text: in bold.
fn highlights(text: &str, names: &[&str], cx: &App) -> Vec<(Range<usize>, HighlightStyle)> {
    let style = HighlightStyle {
        color: Some(cx.theme().foreground),
        font_weight: Some(FontWeight::BOLD),
        ..HighlightStyle::default()
    };
    spots(text, names).into_iter().map(|spot| (spot, style)).collect()
}

/// A text with these names in bold.
pub fn stand_out(text: impl Into<SharedString>, names: &[&str], cx: &App) -> StyledText {
    let text = text.into();
    let highlights = highlights(&text, names, cx);
    StyledText::new(text).with_highlights(highlights)
}

/// Like [`stand_out`], for a text that the user can select and copy. The `id`
/// is unique in the element with an id that it is in.
pub fn selectable(
    id: impl Into<ElementId>,
    text: impl Into<SharedString>,
    names: &[&str],
    cx: &App,
) -> SelectableText {
    let text = text.into();
    let highlights = highlights(&text, names, cx);
    SelectableText::new(id, text).in_paint_order().highlights(highlights)
}

/// The repositories and the branches that the texts of a plan talk about.
pub fn of_plan(plan: &Plan) -> Vec<&str> {
    let repos = plan.repos.iter();
    let repos = repos.flat_map(|repo| [Some(&*repo.name), repo.target.as_deref(), repo.pr_base.as_deref()]);
    let stages = plan.stages.iter().map(|stage| &*stage.branch);
    repos.flatten().chain(stages).collect()
}

pub fn of_changes(repos: &[RepoChanges]) -> Vec<&str> {
    repos.iter().flat_map(|repo| [Some(&*repo.name), repo.branch.as_deref()]).flatten().collect()
}

#[cfg(test)]
mod tests {
    use super::spots;

    fn found<'a>(text: &'a str, names: &[&str]) -> Vec<&'a str> {
        spots(text, names).into_iter().map(|spot| &text[spot]).collect()
    }

    #[test]
    fn names_are_whole_words() {
        assert_eq!(found("Done · in main of api and web", &["api", "web", "main"]), ["main", "api", "web"]);
        assert_eq!(found("api: main cannot move.", &["main", "api"]), ["api", "main"]);
        assert_eq!(found("goes to main.", &["main"]), ["main"]);
        assert_eq!(found("main.rs, src/main, mainly, my-main, ./web, .web", &["main", "web"]), [""; 0]);
    }

    #[test]
    fn the_longest_name_wins() {
        assert_eq!(found("feat/x-y and feat/x", &["feat/x", "feat/x-y", ""]), ["feat/x-y", "feat/x"]);
        assert_eq!(found("the api v2 of api", &["api", "api v2"]), ["api v2", "api"]);
        assert_eq!(found("“año” y año", &["año"]), ["año", "año"]);
    }
}

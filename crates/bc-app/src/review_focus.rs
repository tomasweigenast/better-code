//! What a human has to look at to review the work: the few points that the
//! agent wrote with `bcode ready --review`. They come first in the review, and
//! the summary of the work stays below them, secondary.

use bc_proto::Flow;
use gpui_kit::component::{ActiveTheme, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;

use crate::flow_view::section;
use crate::prose::prose;

/// The review of the last round, if the agent gave one. A round without one
/// has none: an older one never shows.
fn present(flow: &Flow) -> Option<&str> {
    flow.review.as_deref().map(str::trim).filter(|review| !review.is_empty())
}

/// The points to look at, under a title of their own, before everything else.
pub fn look_at(flow: &Flow, cx: &App) -> Option<impl IntoElement + use<>> {
    let review = present(flow)?;
    let theme = cx.theme();
    Some(
        v_flex()
            .id("review-look-at")
            .gap_2()
            .p_3()
            .rounded(theme.radius)
            .border_1()
            .border_color(theme.primary.opacity(0.4))
            .bg(theme.primary.opacity(0.06))
            .child(div().text_sm().font_weight(FontWeight::SEMIBOLD).child("What to look at"))
            .child(div().text_sm().child(prose("look-at-text", review.to_owned()))),
    )
}

/// The summary of the work. Under the points it is secondary: muted.
pub fn summary(flow: &Flow, cx: &App) -> Option<Div> {
    let summary = flow.summary.as_ref().filter(|text| !text.trim().is_empty())?;
    let text = div().text_sm().child(prose("summary-text", summary.clone()));
    let text = match present(flow) {
        Some(_) => text.text_color(cx.theme().muted_foreground),
        None => text,
    };
    Some(section("What it did", cx).child(text))
}

#[cfg(test)]
mod tests {
    use bc_proto::Stage;

    use super::present;

    #[test]
    fn only_the_review_of_the_last_round_counts() {
        let mut flow = crate::model::flow::tests::flow("k", Stage::Approval);
        assert_eq!(present(&flow), None);
        flow.review = Some("  - check the retry\n".into());
        assert_eq!(present(&flow), Some("- check the retry"));
        flow.review = Some("  ".into());
        assert_eq!(present(&flow), None);
    }
}

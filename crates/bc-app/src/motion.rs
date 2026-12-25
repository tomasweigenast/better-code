//! How things move. Motion here explains a change: what appeared, what left,
//! what needs the user. The text of the terminals never waits for it, and all
//! of it is off when the system asks for reduced motion.

use std::time::{Duration, Instant};

use gpui_kit::base::motion::{MotionReveal, Transition, transition};
use gpui_kit::component::ActiveTheme;
use gpui_kit::*;

/// 1 when `on`, 0 when not, and what is between while it changes. Turning back
/// halfway continues from there.
pub fn toggle(id: impl Into<ElementId>, on: bool, window: &mut Window, cx: &mut App) -> f32 {
    let tokens = cx.theme().motion_tokens();
    let policy = Transition::new(tokens.duration_normal).easing(tokens.easing_move.clone());
    transition(id.into(), if on { 1. } else { 0. }, policy, window, cx)
}

/// Shows `element` with a fade. Another `id` in the same place fades again.
pub fn fade_in<E: Styled + IntoElement + 'static>(
    id: impl Into<ElementId>,
    element: E,
    cx: &App,
) -> AnimationElement<E> {
    let duration = cx.theme().motion_tokens().duration_slow;
    element.with_animation(id, Animation::new(duration).with_easing(ease_out_quint()), Styled::opacity)
}

/// Shows `element`, which is relative or absolute, with a fade while it comes
/// down to its place. Another `id` in the same place comes down again.
pub fn drop_in<E: Styled + IntoElement + 'static>(
    id: impl Into<ElementId>,
    element: E,
    cx: &App,
) -> AnimationElement<E> {
    let duration = cx.theme().motion_tokens().duration_normal;
    let animation = Animation::new(duration).with_easing(ease_out_quint());
    element
        .with_animation(id, animation, |element, shown| element.opacity(shown).top(rems(1.5) * (shown - 1.)))
}

/// Like [`fade_in`], for what is only worth showing if it lasts.
pub fn fade_in_late<E: Styled + IntoElement + 'static>(
    id: impl Into<ElementId>,
    element: E,
) -> AnimationElement<E> {
    let late = Animation::new(Duration::from_millis(600)).with_easing(|t| (t * 2. - 1.).max(0.));
    element.with_animation(id, late, Styled::opacity)
}

/// A row that opens or closes its own place in a list.
pub fn reveal(id: impl Into<ElementId>, progress: f32, row: impl IntoElement) -> MotionReveal {
    MotionReveal::new(id, progress, div().opacity(progress).child(row).into_any_element())
}

/// The rows of a list, with the ones that are leaving it.
pub struct Rows<T> {
    rows: Vec<Row<T>>,
}

struct Row<T> {
    item: T,
    leaving: bool,
    /// Where it was when it started to move, and when that was. `None` if it
    /// is in its place.
    moving: Option<(f32, Instant)>,
}

impl<T> Default for Rows<T> {
    fn default() -> Self {
        Self { rows: vec![] }
    }
}

impl<T> Row<T> {
    /// 1 when it is in its place, 0 when it is not there.
    fn progress(&self, now: Instant, duration: Duration) -> f32 {
        let target = if self.leaving { 0. } else { 1. };
        let Some((from, since)) = self.moving else { return target };
        let time = now.saturating_duration_since(since).as_secs_f32() / duration.as_secs_f32();
        if time >= 1. { target } else { from + (target - from) * ease_in_out(time) }
    }

    fn turn(&mut self, leaving: bool, now: Instant, duration: Duration) {
        if self.leaving != leaving {
            self.moving = Some((self.progress(now, duration), now));
            self.leaving = leaving;
        }
    }
}

impl<T> Rows<T> {
    /// Changes the list to `items`. Whatever is new or missing moves during
    /// `duration`; with zero, it is just there or gone.
    pub fn set<K: PartialEq>(
        &mut self,
        items: impl IntoIterator<Item = T>,
        key: impl Fn(&T) -> K,
        now: Instant,
        duration: Duration,
    ) {
        let mut old: Vec<_> = std::mem::take(&mut self.rows).into_iter().map(Some).collect();
        let keys: Vec<_> = old.iter().flatten().map(|row| key(&row.item)).collect();
        // The place in the new list of every old row that is still in it.
        let mut places = vec![None; keys.len()];
        for item in items {
            let known = keys.iter().position(|k| *k == key(&item)).filter(|i| old[*i].is_some());
            let mut row = Row { item, leaving: false, moving: Some((0., now)) };
            if let Some(i) = known
                && let Some(before) = old[i].take()
            {
                places[i] = Some(self.rows.len());
                (row.leaving, row.moving) = (before.leaving, before.moving);
                row.turn(false, now, duration);
            }
            self.rows.push(row);
        }
        // The ones that leave stay under the row that they were under.
        let mut added = 0;
        let mut place = 0;
        for (i, row) in old.into_iter().enumerate() {
            match (row, places[i]) {
                (Some(mut row), _) => {
                    row.turn(true, now, duration);
                    self.rows.insert(place, row);
                    place += 1;
                    added += 1;
                }
                (None, Some(new)) => place = new + added + 1,
                (None, None) => {}
            }
        }
        for row in &mut self.rows {
            row.moving = row.moving.filter(|(_, since)| now.saturating_duration_since(*since) < duration);
        }
        self.rows.retain(|row| !row.leaving || row.moving.is_some());
    }

    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }

    pub fn is_moving(&self) -> bool {
        self.rows.iter().any(|row| row.moving.is_some())
    }

    /// Every row with how much of it shows, from 0 to 1, and whether it is
    /// leaving.
    pub fn iter(&self, now: Instant, duration: Duration) -> impl Iterator<Item = (&T, f32, bool)> {
        self.rows.iter().map(move |row| (&row.item, row.progress(now, duration), row.leaving))
    }
}

/// How long rows take to come and go; zero with reduced motion.
pub fn row_duration(cx: &App) -> Duration {
    if cx.reduce_motion() { Duration::ZERO } else { cx.theme().motion_tokens().duration_normal }
}

#[cfg(test)]
mod tests {
    // Not everything: gpui has a `test` of its own.
    use super::{Duration, Instant, Rows};

    const TIME: Duration = Duration::from_millis(100);

    struct List {
        rows: Rows<&'static str>,
        start: Instant,
    }

    impl List {
        fn new(items: &'static str) -> Self {
            let mut list = Self { rows: Rows::default(), start: Instant::now() };
            list.set_in(items, 0, Duration::ZERO);
            list
        }

        fn set_in(&mut self, items: &'static str, at: u64, duration: Duration) {
            let now = self.start + Duration::from_millis(at);
            self.rows.set(items.split_terminator(' '), |item| *item, now, duration);
        }

        fn set(&mut self, items: &'static str, at: u64) {
            self.set_in(items, at, TIME);
        }

        /// The rows, with how much shows of the ones that move, in percent.
        fn see(&self, at: u64) -> String {
            let now = self.start + Duration::from_millis(at);
            let rows = self.rows.iter(now, TIME).map(|(item, progress, leaving)| {
                let percent = (progress * 100.).round();
                match (leaving, percent) {
                    (false, 100.) => item.to_string(),
                    (false, _) => format!("{item}+{percent}"),
                    (true, _) => format!("{item}-{percent}"),
                }
            });
            rows.collect::<Vec<_>>().join(" ")
        }
    }

    #[test]
    fn the_first_rows_are_just_there() {
        let list = List::new("a b");
        assert_eq!(list.see(0), "a b");
        assert!(!list.rows.is_moving());
    }

    #[test]
    fn a_new_row_opens_its_place() {
        let mut list = List::new("a c");
        list.set("a b c", 0);
        assert_eq!(list.see(0), "a b+0 c");
        assert_eq!(list.see(50), "a b+50 c");
        assert!(list.rows.is_moving());
        list.set("a b c", 100);
        assert_eq!(list.see(100), "a b c");
        assert!(!list.rows.is_moving());
    }

    #[test]
    fn a_row_that_leaves_keeps_its_place_meanwhile() {
        let mut list = List::new("a b c d");
        list.set("a d", 0);
        assert_eq!(list.see(50), "a b-50 c-50 d");
        // Others change meanwhile.
        list.set("d a x", 50);
        assert_eq!(list.see(50), "d a b-50 c-50 x+0");
        list.set("d a x", 100);
        assert_eq!(list.see(100), "d a x+50");
        list.set("", 200);
        assert_eq!(list.see(200), "d-100 a-100 x-100");
        assert!(!list.rows.is_empty());
        list.set("", 300);
        assert!(list.rows.is_empty() && !list.rows.is_moving());
    }

    #[test]
    fn a_row_that_comes_back_turns_around() {
        let mut list = List::new("a");
        list.set("", 0);
        assert_eq!(list.see(50), "a-50");
        list.set("a", 50);
        assert_eq!(list.see(50), "a+50");
        assert_eq!(list.see(100), "a+75");
        list.set("a", 150);
        assert_eq!(list.see(150), "a");
    }

    #[test]
    fn nothing_moves_with_reduced_motion() {
        let mut list = List::new("a b");
        list.set("a", 0);
        list.set_in("b c", 50, Duration::ZERO);
        assert_eq!(list.see(50), "b c");
        assert!(!list.rows.is_moving());
    }

    #[test]
    fn a_repeated_key_is_not_lost() {
        let mut list = List::new("a");
        list.set_in("a a", 0, Duration::ZERO);
        assert_eq!(list.see(0), "a a");
    }
}

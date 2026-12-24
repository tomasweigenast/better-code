//! A terminal in the UI: input handling and state. Painting is in
//! `terminal_element`.

use std::ops::Range;

use async_channel::Receiver;
use bc_term::{Event, GridSize, Mods, MouseAction, MouseButton as TermButton, SelectKind};
// The actions of text fields, so that the Edit menu works in both.
use gpui_kit::component::input::{Copy, Paste};
use gpui_kit::*;

use crate::screen::{Screen, ScreenEvent};
use crate::terminal_element::{Metrics, TerminalElement};

actions!(terminal, [SendTab, SendBackTab]);

const CONTEXT: &str = "Terminal";

pub fn init(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("cmd-c", Copy, Some(CONTEXT)),
        KeyBinding::new("cmd-v", Paste, Some(CONTEXT)),
        // The window uses Tab to move the focus; here it belongs to the program.
        KeyBinding::new("tab", SendTab, Some(CONTEXT)),
        KeyBinding::new("shift-tab", SendBackTab, Some(CONTEXT)),
    ]);
}

pub enum TerminalEvent {
    /// Its size is known for the first time.
    Measured,
    /// The connection to the core ended.
    Lost,
}

impl EventEmitter<TerminalEvent> for TerminalView {}

pub struct TerminalView {
    pub(crate) terminal: Screen,
    focus: FocusHandle,
    size: Option<GridSize>,
    /// Text being composed (a dead key, an input method), not sent yet.
    pub(crate) composing: Option<String>,
    /// Set by the last paint.
    pub(crate) layout: Option<(Bounds<Pixels>, Metrics)>,
    selecting: bool,
    /// The button whose press was reported to the program.
    reported: Option<TermButton>,
    /// The last cell reported, to report moves once per cell.
    last_cell: Option<(usize, usize)>,
    /// Scroll left over from less than one line.
    scroll_rest: f32,
    _events: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

fn mods(m: &Modifiers) -> Mods {
    Mods { shift: m.shift, alt: m.alt, ctrl: m.control, cmd: m.platform }
}

fn term_button(b: MouseButton) -> Option<TermButton> {
    match b {
        MouseButton::Left => Some(TermButton::Left),
        MouseButton::Middle => Some(TermButton::Middle),
        MouseButton::Right => Some(TermButton::Right),
        _ => None,
    }
}

impl TerminalView {
    pub fn new(focus: FocusHandle, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let subscriptions = vec![
            cx.on_focus(&focus, window, |this, _, cx| this.focus_changed(true, cx)),
            cx.on_blur(&focus, window, |this, _, cx| this.focus_changed(false, cx)),
            cx.observe_window_activation(window, |this, window, cx| {
                if this.focus.is_focused(window) {
                    this.focus_changed(window.is_window_active(), cx);
                }
            }),
        ];
        Self {
            terminal: Screen::blank(),
            focus,
            size: None,
            composing: None,
            layout: None,
            selecting: false,
            reported: None,
            last_cell: None,
            scroll_rest: 0.,
            _events: None,
            _subscriptions: subscriptions,
        }
    }

    /// Shows another screen, whose events come from `events`.
    pub fn set_screen(&mut self, screen: Screen, events: Receiver<ScreenEvent>, cx: &mut Context<Self>) {
        self.terminal = screen;
        self.selecting = false;
        self.reported = None;
        self._events = Some(cx.spawn(async move |this, cx| {
            while let Ok(event) = events.recv().await {
                if this.update(cx, |this, cx| this.on_event(event, cx)).is_err() {
                    break;
                }
            }
        }));
        cx.notify();
    }

    /// The size of the last paint, `None` before the first one.
    pub fn size(&self) -> Option<GridSize> {
        self.size
    }

    pub(crate) fn measured(&mut self, size: GridSize, cx: &mut Context<Self>) {
        self.terminal.resize(size);
        if self.size.replace(size).is_none() {
            cx.emit(TerminalEvent::Measured);
        }
    }

    /// A hidden view is not in the window, so notifying it paints nothing;
    /// and its screen sends no other wake until it is painted.
    fn on_event(&mut self, event: ScreenEvent, cx: &mut Context<Self>) {
        match event {
            ScreenEvent::Terminal(Event::Copy(text)) => {
                cx.write_to_clipboard(ClipboardItem::new_string(text));
            }
            // The core tracks the title and the end of its sessions.
            ScreenEvent::Terminal(Event::Wake | Event::Bell | Event::Title(_) | Event::Exit(_)) => {}
            ScreenEvent::Lost => cx.emit(TerminalEvent::Lost),
        }
        cx.notify();
    }

    fn focus_changed(&mut self, focused: bool, cx: &mut Context<Self>) {
        let report = self.terminal.lock().focus_changed(focused);
        self.terminal.write(report.unwrap_or_default());
        cx.notify();
    }

    /// Sends what the user typed, which also returns to the live screen.
    fn send(&mut self, bytes: Vec<u8>, cx: &mut Context<Self>) {
        let mut emulator = self.terminal.lock();
        emulator.scroll_to_bottom();
        emulator.select_clear();
        drop(emulator);
        self.terminal.write(bytes);
        cx.notify();
    }

    fn send_key(&mut self, key: &str, m: Mods, cx: &mut Context<Self>) -> bool {
        let bytes = self.terminal.lock().key(key, m);
        let handled = bytes.is_some();
        if let Some(bytes) = bytes {
            self.send(bytes, cx);
        }
        handled
    }

    fn on_key_down(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let m = &event.keystroke.modifiers;
        // Fn+arrow arrives as home, end...; the rest types text.
        if self.send_key(&event.keystroke.key, mods(m), cx) {
            cx.stop_propagation();
        }
    }

    fn copy(&mut self, _: &Copy, _: &mut Window, cx: &mut Context<Self>) {
        let text = self.terminal.lock().selected_text();
        if let Some(text) = text {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
        }
    }

    fn paste(&mut self, _: &Paste, _: &mut Window, cx: &mut Context<Self>) {
        let Some(item) = cx.read_from_clipboard() else { return };
        self.paste_item(&item, cx);
    }

    fn paste_item(&mut self, item: &ClipboardItem, cx: &mut Context<Self>) {
        let mut image = false;
        for entry in &item.entries {
            match entry {
                ClipboardEntry::ExternalPaths(paths) => return self.paste_paths(paths, cx),
                ClipboardEntry::Image(_) => image = true,
                ClipboardEntry::String(_) => {}
            }
        }
        match item.text().filter(|t| !t.is_empty()) {
            Some(text) => {
                let bytes = self.terminal.lock().paste(&text);
                self.send(bytes, cx);
            }
            // Claude Code takes images from the clipboard itself on Ctrl+V.
            None if image => {
                self.send_key("v", Mods { ctrl: true, ..Mods::default() }, cx);
            }
            None => {}
        }
    }

    fn paste_paths(&mut self, paths: &ExternalPaths, cx: &mut Context<Self>) {
        let text =
            paths.paths().iter().map(|p| shell_quote(&p.to_string_lossy())).collect::<Vec<_>>().join(" ");
        let bytes = self.terminal.lock().paste(&text);
        self.send(bytes, cx);
    }

    /// The cell under a window position, and whether it is on its right half.
    fn cell_at(&self, position: Point<Pixels>) -> (usize, usize, bool) {
        let Some((bounds, metrics)) = self.layout else { return (0, 0, false) };
        let x = ((position.x - bounds.left()) / metrics.cell.width).max(0.);
        let y = ((position.y - bounds.top()) / metrics.cell.height).max(0.);
        (x as usize, y as usize, x.fract() >= 0.5)
    }

    /// Reports a mouse event if the program handles the mouse. Shift keeps it
    /// for selecting text, as in other terminals.
    fn report(&mut self, action: MouseAction, m: &Modifiers, cell: (usize, usize)) -> bool {
        if m.shift {
            return false;
        }
        let bytes = self.terminal.lock().mouse(action, mods(m), cell.0, cell.1);
        let sent = bytes.is_some();
        self.terminal.write(bytes.unwrap_or_default());
        sent
    }

    pub(crate) fn on_mouse_down(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        window.focus(&self.focus, cx);
        let (col, row, right) = self.cell_at(event.position);
        if event.modifiers.platform && event.button == MouseButton::Left {
            let link = self.terminal.lock().link_at(col, row);
            if let Some(link) = link {
                cx.open_url(&link);
            }
            return;
        }
        let Some(button) = term_button(event.button) else { return };
        if self.terminal.lock().wants_mouse() && !event.modifiers.shift {
            if self.report(MouseAction::Press(button), &event.modifiers, (col, row)) {
                self.reported = Some(button);
                self.last_cell = Some((col, row));
            }
            return;
        }
        if button == TermButton::Left {
            let kind = match event.click_count {
                2 => SelectKind::Word,
                n if n >= 3 => SelectKind::Line,
                _ => SelectKind::Simple,
            };
            self.terminal.lock().select_start(kind, col, row, right);
            self.selecting = true;
            cx.notify();
        }
    }

    pub(crate) fn on_mouse_move(&mut self, event: &MouseMoveEvent, inside: bool, cx: &mut Context<Self>) {
        let (col, row, right) = self.cell_at(event.position);
        if self.selecting {
            self.terminal.lock().select_update(col, row, right);
            cx.notify();
        } else if (inside || self.reported.is_some()) && self.last_cell != Some((col, row)) {
            self.last_cell = Some((col, row));
            self.report(MouseAction::Move(self.reported), &event.modifiers, (col, row));
        }
    }

    pub(crate) fn on_mouse_up(&mut self, event: &MouseUpEvent, cx: &mut Context<Self>) {
        let Some(button) = term_button(event.button) else { return };
        if self.reported == Some(button) {
            self.reported = None;
            let (col, row, _) = self.cell_at(event.position);
            self.report(MouseAction::Release(button), &event.modifiers, (col, row));
        }
        if button == TermButton::Left && std::mem::take(&mut self.selecting) {
            cx.notify();
        }
    }

    pub(crate) fn on_scroll(&mut self, event: &ScrollEvent, cx: &mut Context<Self>) {
        let Some((_, metrics)) = self.layout else { return };
        if event.touch_phase == TouchPhase::Started {
            self.scroll_rest = 0.;
        }
        self.scroll_rest += event.delta.pixel_delta(metrics.cell.height).y / metrics.cell.height;
        let lines = self.scroll_rest.trunc();
        self.scroll_rest -= lines;
        if lines == 0. {
            return;
        }
        let (col, row, _) = self.cell_at(event.position);
        let bytes = self.terminal.lock().wheel(lines as i32, mods(&event.modifiers), col, row);
        self.terminal.write(bytes.unwrap_or_default());
        cx.notify();
    }
}

/// Quotes a path only when a shell would split or expand it.
fn shell_quote(path: &str) -> String {
    let plain = |c: char| c.is_alphanumeric() || "/._-+:@%,=".contains(c);
    if !path.is_empty() && path.chars().all(plain) {
        path.to_owned()
    } else {
        format!("'{}'", path.replace('\'', r"'\''"))
    }
}

impl Focusable for TerminalView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

/// Text from the keyboard, after dead keys and input methods.
impl EntityInputHandler for TerminalView {
    fn text_for_range(
        &mut self,
        _: Range<usize>,
        _: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        None
    }

    fn selected_text_range(
        &mut self,
        _: bool,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        let end = self.composing.as_ref().map_or(0, |t| t.encode_utf16().count());
        Some(UTF16Selection { range: end..end, reversed: false })
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        self.composing.as_ref().map(|t| 0..t.encode_utf16().count())
    }

    fn unmark_text(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        self.composing = None;
        cx.notify();
    }

    fn replace_text_in_range(
        &mut self,
        _: Option<Range<usize>>,
        text: &str,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.composing = None;
        if text.is_empty() {
            cx.notify();
        } else {
            self.send(text.as_bytes().to_vec(), cx);
        }
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        _: Option<Range<usize>>,
        text: &str,
        _: Option<Range<usize>>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.composing = (!text.is_empty()).then(|| text.to_owned());
        cx.notify();
    }

    fn paste(&mut self, item: ClipboardItem, _: &mut Window, cx: &mut Context<Self>) {
        self.paste_item(&item, cx);
    }

    /// Where input method windows go: the cursor.
    fn bounds_for_range(
        &mut self,
        _: Range<usize>,
        bounds: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let (_, metrics) = self.layout?;
        let cursor = self.terminal.lock().frame(true).cursor?;
        Some(Bounds::new(
            bounds.origin
                + point(metrics.cell.width * cursor.col as f32, metrics.cell.height * cursor.row as f32),
            metrics.cell,
        ))
    }

    fn character_index_for_point(
        &mut self,
        _: Point<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<usize> {
        None
    }
}

impl Render for TerminalView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .id("terminal")
            .key_context(CONTEXT)
            .track_focus(&self.focus)
            .size_full()
            .on_action(cx.listener(Self::copy))
            .on_action(cx.listener(Self::paste))
            .on_action(cx.listener(|this, _: &SendTab, _, cx| {
                this.send_key("tab", Mods::default(), cx);
            }))
            .on_action(cx.listener(|this, _: &SendBackTab, _, cx| {
                this.send_key("tab", Mods { shift: true, ..Mods::default() }, cx);
            }))
            .on_key_down(cx.listener(Self::on_key_down))
            .on_drop(cx.listener(|this, paths: &ExternalPaths, _, cx| this.paste_paths(paths, cx)))
            .child(TerminalElement::new(cx.entity(), self.focus.clone()))
    }
}

#[cfg(test)]
mod tests {
    use super::shell_quote;

    #[test]
    fn quotes_only_when_needed() {
        assert_eq!(shell_quote("/tmp/señal-1.png"), "/tmp/señal-1.png");
        assert_eq!(shell_quote("/tmp/a b.png"), "'/tmp/a b.png'");
        assert_eq!(shell_quote("it's"), r"'it'\''s'");
    }
}

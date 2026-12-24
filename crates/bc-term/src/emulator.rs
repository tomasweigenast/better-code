use std::sync::Arc;
use std::time::Instant;

use alacritty_terminal::event::{Event as TermEvent, EventListener, WindowSize};
use alacritty_terminal::grid::{Dimensions, Scroll};
use alacritty_terminal::index::{Column, Line, Point, Side};
use alacritty_terminal::selection::{Selection, SelectionType};
use alacritty_terminal::term::cell::Flags;
use alacritty_terminal::term::{Config, Term, TermMode, viewport_to_point};
use alacritty_terminal::vte::ansi::Processor;
use parking_lot::Mutex;

use crate::dump::dump;
use crate::frame::{self, Frame};
use crate::keys::{Mods, encode_key};
use crate::mouse::{self, MouseAction};
use crate::palette::Palette;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GridSize {
    pub cols: u16,
    pub rows: u16,
    /// Cell size in pixels, for programs that ask (0 if unknown).
    pub cell_width: u16,
    pub cell_height: u16,
}

impl GridSize {
    pub fn new(cols: u16, rows: u16) -> Self {
        Self { cols, rows, cell_width: 0, cell_height: 0 }
    }
}

impl Dimensions for GridSize {
    fn total_lines(&self) -> usize {
        self.rows as usize
    }
    fn screen_lines(&self) -> usize {
        self.rows as usize
    }
    fn columns(&self) -> usize {
        self.cols as usize
    }
}

/// What program output asks for, besides changing the screen.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Effect {
    /// Bytes to write back to the PTY (answers to queries).
    Reply(Vec<u8>),
    /// `None` restores the default title.
    Title(Option<String>),
    /// Text for the clipboard (OSC 52).
    Copy(String),
    Bell,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SelectKind {
    Simple,
    Word,
    Line,
}

#[derive(Clone, Default)]
struct Events(Arc<Mutex<Vec<TermEvent>>>);

impl EventListener for Events {
    fn send_event(&self, event: TermEvent) {
        self.0.lock().push(event);
    }
}

/// A terminal screen. Rows and columns in its methods are viewport cells.
pub struct Emulator {
    term: Term<Events>,
    parser: Processor,
    events: Events,
    palette: Palette,
    size: GridSize,
    /// The program wants to know when the colors turn dark or light (mode
    /// 2031, which the terminal library does not have).
    reports_colors: bool,
}

/// How the library answers a program that asks if there is mode 2031.
const NO_COLOR_REPORTS: &str = "\x1b[?2031;0$y";

/// The `CSI ? numbers final` sequences in `bytes`.
fn private_sequences(bytes: &[u8]) -> impl Iterator<Item = (&[u8], u8)> {
    bytes.split(|b| *b == 0x1b).skip(1).filter_map(|rest| {
        let rest = rest.strip_prefix(b"[?")?;
        let end = rest.iter().position(|b| !matches!(b, b'0'..=b'9' | b';'))?;
        Some((&rest[..end], rest[end]))
    })
}

impl Emulator {
    pub fn new(size: GridSize, palette: Palette, scrollback: usize) -> Self {
        let events = Events::default();
        let config = Config { scrolling_history: scrollback, kitty_keyboard: true, ..Config::default() };
        Self {
            term: Term::new(config, &size, events.clone()),
            parser: Processor::new(),
            events,
            palette,
            size,
            reports_colors: false,
        }
    }

    /// Processes program output. Sequences about color reports only work whole,
    /// which is how [`crate::Terminal`] reads them.
    pub fn feed(&mut self, bytes: &[u8]) -> Vec<Effect> {
        self.parser.advance(&mut self.term, bytes);
        let mut asked = false;
        for (numbers, kind) in private_sequences(bytes) {
            let has = |n: &[u8]| numbers.split(|b| *b == b';').any(|number| number == n);
            match kind {
                b'h' | b'l' if has(b"2031") => self.reports_colors = kind == b'h',
                b'n' if has(b"996") => asked = true,
                _ => {}
            }
        }
        let mut effects = self.effects();
        if asked {
            effects.push(Effect::Reply(self.color_report()));
        }
        effects
    }

    fn color_report(&self) -> Vec<u8> {
        let report: &[u8] = if self.palette.is_dark() { b"\x1b[?997;1n" } else { b"\x1b[?997;2n" };
        report.to_vec()
    }

    /// When a synchronized update must be shown even if it did not end.
    pub fn sync_deadline(&self) -> Option<Instant> {
        self.parser.sync_timeout().sync_timeout()
    }

    /// Ends a synchronized update whose deadline passed.
    pub fn end_sync(&mut self) -> Vec<Effect> {
        self.parser.stop_sync(&mut self.term);
        self.effects()
    }

    fn effects(&mut self) -> Vec<Effect> {
        let events = std::mem::take(&mut *self.events.0.lock());
        events
            .into_iter()
            .filter_map(|event| match event {
                TermEvent::PtyWrite(text) if text == NO_COLOR_REPORTS => {
                    let state = if self.reports_colors { 1 } else { 2 };
                    Some(Effect::Reply(format!("\x1b[?2031;{state}$y").into_bytes()))
                }
                TermEvent::PtyWrite(text) => Some(Effect::Reply(text.into_bytes())),
                TermEvent::ColorRequest(i, format) => {
                    let color = self.term.colors()[i].unwrap_or_else(|| self.palette.index(i).into());
                    Some(Effect::Reply(format(color).into_bytes()))
                }
                TermEvent::TextAreaSizeRequest(format) => Some(Effect::Reply(
                    format(WindowSize {
                        num_lines: self.size.rows,
                        num_cols: self.size.cols,
                        cell_width: self.size.cell_width,
                        cell_height: self.size.cell_height,
                    })
                    .into_bytes(),
                )),
                TermEvent::Title(title) => Some(Effect::Title(Some(title))),
                TermEvent::ResetTitle => Some(Effect::Title(None)),
                TermEvent::ClipboardStore(_, text) => Some(Effect::Copy(text)),
                TermEvent::Bell => Some(Effect::Bell),
                // Reading the clipboard is refused: any program (or a file
                // printed with cat) could steal it.
                _ => None,
            })
            .collect()
    }

    pub fn size(&self) -> GridSize {
        self.size
    }

    pub fn resize(&mut self, size: GridSize) {
        if size.cols > 0 && size.rows > 0 && size != self.size {
            self.size = size;
            self.term.resize(size);
        }
    }

    pub fn palette(&self) -> &Palette {
        &self.palette
    }

    /// Changes the colors. Returns what a program that follows them must
    /// receive.
    pub fn set_palette(&mut self, palette: Palette) -> Option<Vec<u8>> {
        let turned = self.palette.is_dark() != palette.is_dark();
        self.palette = palette;
        (turned && self.reports_colors).then(|| self.color_report())
    }

    pub fn frame(&self, focused: bool) -> Frame {
        frame::build(&self.term, &self.palette, focused)
    }

    /// Output that draws this screen on a terminal of the same size that was
    /// just reset, with up to `history` lines above it.
    pub fn dump(&self, history: usize) -> Vec<u8> {
        dump(&self.term, history)
    }

    /// The text on the screen and up to `history` lines above it.
    pub fn text(&self, history: usize) -> String {
        let grid = self.term.grid();
        let first = Point::new(Line(-(history.min(grid.history_size()) as i32)), Column(0));
        let text = self.term.bounds_to_string(first, Point::new(grid.bottommost_line(), grid.last_column()));
        text.trim_end().to_owned()
    }

    pub fn alternate_screen(&self) -> bool {
        self.mode().contains(TermMode::ALT_SCREEN)
    }

    fn mode(&self) -> TermMode {
        *self.term.mode()
    }

    /// See [`encode_key`].
    pub fn key(&self, key: &str, mods: Mods) -> Option<Vec<u8>> {
        encode_key(key, mods, self.mode())
    }

    /// Whether the program handles the mouse itself.
    pub fn wants_mouse(&self) -> bool {
        self.mode().intersects(TermMode::MOUSE_MODE)
    }

    /// The report for a mouse event, if the program wants it.
    pub fn mouse(&self, action: MouseAction, mods: Mods, col: usize, row: usize) -> Option<Vec<u8>> {
        mouse::encode(action, mods, col, row, self.mode())
    }

    /// Turns the wheel by `lines` (positive: up). It scrolls the history, or
    /// returns what a program that owns the screen must receive.
    pub fn wheel(&mut self, lines: i32, mods: Mods, col: usize, row: usize) -> Option<Vec<u8>> {
        let n = lines.unsigned_abs() as usize;
        if self.wants_mouse() {
            let action = if lines > 0 { MouseAction::WheelUp } else { MouseAction::WheelDown };
            return Some(self.mouse(action, mods, col, row)?.repeat(n));
        }
        if self.alternate_screen() {
            if !self.mode().contains(TermMode::ALTERNATE_SCROLL) {
                return None;
            }
            return Some(self.key(if lines > 0 { "up" } else { "down" }, Mods::default())?.repeat(n));
        }
        self.term.scroll_display(Scroll::Delta(lines));
        None
    }

    pub fn scroll_to_bottom(&mut self) {
        self.term.scroll_display(Scroll::Bottom);
    }

    /// Text as a paste: newlines become Enter, and in bracketed mode the text
    /// cannot end the paste early and run as typed keys.
    pub fn paste(&self, text: &str) -> Vec<u8> {
        let text = text.replace("\r\n", "\r").replace('\n', "\r");
        if !self.mode().contains(TermMode::BRACKETED_PASTE) {
            return text.into_bytes();
        }
        let safe = text.replace('\x1b', "");
        format!("\x1b[200~{safe}\x1b[201~").into_bytes()
    }

    /// The report for the window gaining or losing focus, if wanted.
    pub fn focus_changed(&self, focused: bool) -> Option<Vec<u8>> {
        let report: &[u8] = if focused { b"\x1b[I" } else { b"\x1b[O" };
        self.mode().contains(TermMode::FOCUS_IN_OUT).then(|| report.to_vec())
    }

    fn point(&self, col: usize, row: usize) -> Point {
        let row = row.min(self.term.screen_lines() - 1);
        let col = col.min(self.term.columns() - 1);
        viewport_to_point(self.term.grid().display_offset(), Point::new(row, Column(col)))
    }

    fn side(right: bool) -> Side {
        if right { Side::Right } else { Side::Left }
    }

    /// Starts a selection; `right` is whether the pointer is on the right
    /// half of the cell.
    pub fn select_start(&mut self, kind: SelectKind, col: usize, row: usize, right: bool) {
        let ty = match kind {
            SelectKind::Simple => SelectionType::Simple,
            SelectKind::Word => SelectionType::Semantic,
            SelectKind::Line => SelectionType::Lines,
        };
        self.term.selection = Some(Selection::new(ty, self.point(col, row), Self::side(right)));
    }

    pub fn select_update(&mut self, col: usize, row: usize, right: bool) {
        let point = self.point(col, row);
        if let Some(selection) = &mut self.term.selection {
            selection.update(point, Self::side(right));
        }
    }

    pub fn select_clear(&mut self) {
        self.term.selection = None;
    }

    pub fn selected_text(&self) -> Option<String> {
        self.term.selection_to_string().filter(|s| !s.is_empty())
    }

    /// The link at a cell: an OSC 8 hyperlink, or a URL in the text.
    pub fn link_at(&self, col: usize, row: usize) -> Option<String> {
        let point = self.point(col, row);
        let grid = self.term.grid();
        if let Some(link) = grid[point].hyperlink() {
            return Some(link.uri().to_owned());
        }
        // The whole logical line, following soft wraps both ways.
        let wraps = |line: Line| grid[line][grid.last_column()].flags.contains(Flags::WRAPLINE);
        let (mut first, mut last) = (point.line, point.line);
        while first > grid.topmost_line() && wraps(first - 1usize) {
            first -= 1usize;
        }
        while last < grid.bottommost_line() && wraps(last) {
            last += 1usize;
        }
        let mut chars = Vec::new();
        let mut at = 0;
        let mut line = first;
        while line <= last {
            for col in 0..grid.columns() {
                if (line, col) == (point.line, point.column.0) {
                    at = chars.len();
                }
                let cell = &grid[line][Column(col)];
                if !cell.flags.intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER) {
                    chars.push(cell.c);
                }
            }
            line += 1usize;
        }
        url_at(&chars, at)
    }
}

fn url_at(chars: &[char], at: usize) -> Option<String> {
    let in_url = |c: char| !c.is_whitespace() && !c.is_control() && !"<>\"'`{}|\\^│".contains(c);
    if !chars.get(at).copied().is_some_and(in_url) {
        return None;
    }
    let start = chars[..at].iter().rposition(|&c| !in_url(c)).map_or(0, |i| i + 1);
    let end = chars[at..].iter().position(|&c| !in_url(c)).map_or(chars.len(), |i| at + i);
    let word: String = chars[start..end].iter().collect();
    let scheme = ["https://", "http://", "file://"].iter().filter_map(|s| word.find(s)).min()?;
    // The pointer may be on text glued before the URL, such as "(".
    if at - start < word[..scheme].chars().count() {
        return None;
    }
    let mut url = &word[scheme..];
    loop {
        let trimmed = url.trim_end_matches(['.', ',', ';', ':', '!', '?']);
        // A closing bracket belongs to the URL only if it was opened in it.
        let unopened = |open, close| {
            trimmed.ends_with(close) && trimmed.matches(close).count() > trimmed.matches(open).count()
        };
        let trimmed =
            if unopened('(', ')') || unopened('[', ']') { &trimmed[..trimmed.len() - 1] } else { trimmed };
        if trimmed.len() == url.len() {
            break;
        }
        url = trimmed;
    }
    (!url.ends_with("://")).then(|| url.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::frame::{CursorShape, Underline};
    use crate::mouse::MouseButton;
    use crate::palette::Rgb;

    fn emulator(cols: u16, rows: u16, input: &str) -> Emulator {
        let mut e = Emulator::new(GridSize::new(cols, rows), Palette::DARK, 100);
        e.feed(input.as_bytes());
        e
    }

    fn runs(e: &Emulator, row: usize) -> Vec<(usize, usize, String)> {
        e.frame(true).rows[row].runs.iter().map(|r| (r.col, r.cells, r.text.clone())).collect()
    }

    #[test]
    fn merges_runs_by_style() {
        let e = emulator(40, 2, "hola que tal \x1b[31mrojo \x1b[1mfuerte\x1b[0m   ");
        assert_eq!(
            runs(&e, 0),
            [(0, 12, "hola que tal".into()), (13, 4, "rojo".into()), (18, 6, "fuerte".into())]
        );
        let frame = e.frame(true);
        assert_eq!(frame.rows[0].runs[1].color, Palette::DARK.ansi[1]);
        assert!(frame.rows[0].runs[2].bold);
        assert!(frame.rows[1].runs.is_empty());
    }

    #[test]
    fn wide_and_combining_characters() {
        let e = emulator(20, 1, "ñandú 日本 e\u{301}x");
        assert_eq!(
            runs(&e, 0),
            [(0, 5, "ñandú".into()), (6, 2, "日".into()), (8, 2, "本".into()), (11, 2, "e\u{301}x".into())]
        );
    }

    #[test]
    fn a_two_letter_run_is_not_a_wide_character() {
        let e = emulator(20, 1, "ño hay");
        assert_eq!(runs(&e, 0), [(0, 6, "ño hay".into())]);
    }

    #[test]
    fn colors_fills_and_inverse() {
        let e = emulator(20, 1, "\x1b[48;2;10;20;30mab\x1b[0m\x1b[7mcd\x1b[0m\x1b[38;5;196me");
        let row = &e.frame(true).rows[0];
        assert_eq!(row.fills[0], crate::Fill { col: 0, cells: 2, color: Rgb(10, 20, 30) });
        assert_eq!(row.fills[1], crate::Fill { col: 2, cells: 2, color: Palette::DARK.foreground });
        assert_eq!(row.runs[1].color, Palette::DARK.background);
        assert_eq!(row.runs[2].color, Rgb(255, 0, 0));
    }

    #[test]
    fn blocks_and_underlines() {
        let e = emulator(20, 1, "▐█ \x1b[4mab\x1b[0m\x1b[4:3mcd");
        let row = &e.frame(true).rows[0];
        assert_eq!(row.blocks.iter().map(|b| (b.0, b.1)).collect::<Vec<_>>(), [(0, '▐'), (1, '█')]);
        assert_eq!(row.runs[0].underline.unwrap().0, Underline::Straight);
        assert_eq!(row.runs[1].underline.unwrap().0, Underline::Curly);
    }

    #[test]
    fn cursor() {
        let mut e = emulator(10, 2, "a\r\nb");
        let c = e.frame(true).cursor.unwrap();
        assert_eq!((c.col, c.row, c.shape), (1, 1, CursorShape::Block));
        assert_eq!(e.frame(false).cursor.unwrap().shape, CursorShape::Hollow);
        e.feed(b"\x1b[?25l");
        assert_eq!(e.frame(true).cursor, None);
    }

    #[test]
    fn answers_queries() {
        let mut e = emulator(10, 2, "");
        assert_eq!(e.feed(b"\x1b[6n"), [Effect::Reply(b"\x1b[1;1R".to_vec())]);
        let [Effect::Reply(bg)] = &e.feed(b"\x1b]11;?\x07")[..] else { panic!("no reply") };
        assert!(String::from_utf8_lossy(bg).contains("rgb:1616/1818/1d1d"), "{bg:?}");
        assert_eq!(e.feed(b"\x1b]2;hola\x07"), [Effect::Title(Some("hola".into()))]);
        assert_eq!(e.feed(b"\x1b]52;c;aG9sYQ==\x07"), [Effect::Copy("hola".into())]);
        assert_eq!(e.feed(b"\x1b]52;c;?\x07"), []);
    }

    #[test]
    fn kitty_keyboard_follows_the_program() {
        let shift = Mods { shift: true, ..Mods::default() };
        let mut e = emulator(10, 2, "");
        assert_eq!(e.key("enter", shift).unwrap(), b"\x1b\r");
        e.feed(b"\x1b[>1u");
        assert_eq!(e.key("enter", shift).unwrap(), b"\x1b[13;2u");
        e.feed(b"\x1b[<u");
        assert_eq!(e.key("enter", shift).unwrap(), b"\x1b\r");
    }

    #[test]
    fn paste_cannot_escape_the_brackets() {
        let mut e = emulator(10, 2, "");
        assert_eq!(e.paste("a\nb"), b"a\rb");
        e.feed(b"\x1b[?2004h");
        assert_eq!(e.paste("a\r\nb\x1b[201~rm"), b"\x1b[200~a\rb[201~rm\x1b[201~");
    }

    #[test]
    fn wheel_scrolls_or_reports() {
        let mut e = emulator(10, 2, "1\r\n2\r\n3\r\n4");
        assert_eq!(e.wheel(1, Mods::default(), 0, 0), None);
        assert_eq!(e.frame(true).display_offset, 1);
        assert_eq!(runs(&e, 0), [(0, 1, "2".into())]);
        e.scroll_to_bottom();
        e.feed(b"\x1b[?1049h");
        assert_eq!(e.wheel(-2, Mods::default(), 0, 0).unwrap(), b"\x1b[B\x1b[B");
        e.feed(b"\x1b[?1000h\x1b[?1006h");
        assert_eq!(e.wheel(2, Mods::default(), 1, 1).unwrap(), b"\x1b[<64;2;2M\x1b[<64;2;2M");
        assert!(e.mouse(MouseAction::Press(MouseButton::Left), Mods::default(), 0, 0).is_some());
    }

    #[test]
    fn selection() {
        let mut e = emulator(20, 2, "hola mundo\r\nchau");
        e.select_start(SelectKind::Simple, 5, 0, false);
        e.select_update(3, 1, true);
        assert_eq!(e.selected_text().unwrap(), "mundo\nchau");
        assert_eq!(e.frame(true).rows[1].selection, Some((0, 4)));
        e.select_start(SelectKind::Word, 6, 0, false);
        assert_eq!(e.selected_text().unwrap(), "mundo");
        e.select_clear();
        assert_eq!(e.selected_text(), None);
    }

    #[test]
    fn links() {
        let e = emulator(20, 4, "ver (https://a.dev/x_(1)?q=ñ).\r\n\x1b]8;;https://b.dev\x07acá\x1b]8;;\x07");
        assert_eq!(e.link_at(8, 0).unwrap(), "https://a.dev/x_(1)?q=ñ");
        // Same URL from the part wrapped to the next row.
        assert_eq!(e.link_at(2, 1).unwrap(), "https://a.dev/x_(1)?q=ñ");
        assert_eq!(e.link_at(1, 0), None);
        assert_eq!(e.link_at(1, 2).unwrap(), "https://b.dev");
    }

    #[test]
    fn synchronized_updates_wait() {
        let mut e = emulator(10, 1, "viejo");
        e.feed(b"\x1b[?2026h\r\x1b[Knuevo");
        assert_eq!(runs(&e, 0), [(0, 5, "viejo".into())]);
        assert!(e.sync_deadline().is_some());
        e.end_sync();
        assert_eq!(runs(&e, 0), [(0, 5, "nuevo".into())]);
        assert!(e.sync_deadline().is_none());
    }

    #[test]
    fn programs_follow_the_colors_if_they_ask() {
        let mut e = Emulator::new(GridSize::new(10, 2), Palette::DARK, 0);
        let reply = |text: &str| vec![Effect::Reply(text.as_bytes().to_vec())];
        assert_eq!(e.feed(b"\x1b[?996n"), reply("\x1b[?997;1n"));
        assert_eq!(e.feed(b"\x1b[?2031$p"), reply("\x1b[?2031;2$y"));
        assert_eq!(e.set_palette(Palette::LIGHT), None, "nobody asked");
        assert_eq!(e.feed(b"\x1b[?996n"), reply("\x1b[?997;2n"));
        assert_eq!(e.feed(b"\x1b]11;?\x07"), reply("\x1b]11;rgb:fcfc/fcfc/fdfd\x07"));

        // Among others, and in the middle of text.
        assert_eq!(e.feed(b"a\x1b[1mb\x1b[?1004;2031hc"), []);
        assert_eq!(e.feed(b"\x1b[?2031$p"), reply("\x1b[?2031;1$y"));
        assert_eq!(e.set_palette(Palette::DARK).as_deref(), Some(&b"\x1b[?997;1n"[..]));
        assert_eq!(e.set_palette(Palette::DARK), None, "nothing changed");
        assert_eq!(e.feed(b"\x1b[?2031l"), []);
        assert_eq!(e.set_palette(Palette::LIGHT), None);
        assert_eq!(e.text(0), "abc");

        // Sequences that only look like it, or that are cut.
        for bytes in [&b"\x1b[?20310h"[..], b"\x1b[2031h", b"\x1b[?2031", b"\x1b[?", b"\x1b"] {
            e.feed(bytes);
        }
        assert_eq!(e.set_palette(Palette::DARK), None);
    }
}

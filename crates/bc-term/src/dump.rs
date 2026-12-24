//! The current screen as terminal output, for someone who starts watching late.

use std::fmt::Write;

use alacritty_terminal::event::EventListener;
use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::index::{Column, Line};
use alacritty_terminal::term::cell::{Cell, Flags};
use alacritty_terminal::term::{Term, TermMode};
use alacritty_terminal::vte::ansi::{Color, CursorShape, NamedColor};

/// Private modes that are off in a terminal that was just reset.
const MODES: [(TermMode, &str); 10] = [
    (TermMode::APP_CURSOR, "?1"),
    (TermMode::MOUSE_REPORT_CLICK, "?1000"),
    (TermMode::MOUSE_DRAG, "?1002"),
    (TermMode::MOUSE_MOTION, "?1003"),
    (TermMode::FOCUS_IN_OUT, "?1004"),
    (TermMode::UTF8_MOUSE, "?1005"),
    (TermMode::SGR_MOUSE, "?1006"),
    (TermMode::BRACKETED_PASTE, "?2004"),
    (TermMode::INSERT, "4"),
    (TermMode::LINE_FEED_NEW_LINE, "20"),
];

/// Output that leaves a terminal of the same size, just reset, like `term`,
/// with up to `history` lines above the screen. Of a program on the alternate
/// screen, the main one is lost.
pub(crate) fn dump<T: EventListener>(term: &Term<T>, history: usize) -> Vec<u8> {
    let grid = term.grid();
    let mode = *term.mode();
    let alternate = mode.contains(TermMode::ALT_SCREEN);
    let mut out = Writer { out: String::new(), pen: Cell::default() };
    if alternate {
        out.push("\x1b[?1049h\x1b[H");
    }
    let above = if alternate { 0 } else { history.min(grid.history_size()) };
    let last = grid.bottommost_line();
    let mut line = Line(-(above as i32));
    while line <= last {
        let row = &grid[line];
        let wraps = row[grid.last_column()].flags.contains(Flags::WRAPLINE);
        // A line that wraps is written whole, so that the terminal wraps it too.
        let width = if wraps {
            grid.columns()
        } else {
            (0..grid.columns()).rev().find(|&c| !is_blank(&row[Column(c)])).map_or(0, |c| c + 1)
        };
        for col in 0..width {
            out.cell(&row[Column(col)]);
        }
        if !wraps && line < last {
            // New lines take the current background when they scroll.
            out.style(&Cell::default());
            out.push("\r\n");
        }
        line += 1usize;
    }

    for (i, color) in (0..alacritty_terminal::term::color::COUNT).filter_map(|i| Some((i, term.colors()[i]?)))
    {
        let code = match i {
            0..=255 => format!("4;{i}"),
            _ if i == NamedColor::Foreground as usize => "10".into(),
            _ if i == NamedColor::Background as usize => "11".into(),
            _ if i == NamedColor::Cursor as usize => "12".into(),
            _ => continue,
        };
        let _ = write!(out.out, "\x1b]{code};rgb:{:02x}/{:02x}/{:02x}\x1b\\", color.r, color.g, color.b);
    }

    let cursor = &grid.cursor;
    let _ = write!(out.out, "\x1b[{};{}H", cursor.point.line.0 + 1, cursor.point.column.0 + 1);
    out.style(&cursor.template);
    for (flag, code) in MODES {
        if mode.contains(flag) {
            let _ = write!(out.out, "\x1b[{code}h");
        }
    }
    // These are on by default.
    for (flag, code) in [(TermMode::LINE_WRAP, "?7"), (TermMode::ALTERNATE_SCROLL, "?1007")] {
        if !mode.contains(flag) {
            let _ = write!(out.out, "\x1b[{code}l");
        }
    }
    if mode.contains(TermMode::APP_KEYPAD) {
        out.push("\x1b=");
    }
    let kitty = [
        TermMode::DISAMBIGUATE_ESC_CODES,
        TermMode::REPORT_EVENT_TYPES,
        TermMode::REPORT_ALTERNATE_KEYS,
        TermMode::REPORT_ALL_KEYS_AS_ESC,
        TermMode::REPORT_ASSOCIATED_TEXT,
    ];
    let bits: u8 = kitty.iter().enumerate().map(|(i, &m)| (mode.contains(m) as u8) << i).sum();
    if bits != 0 {
        let _ = write!(out.out, "\x1b[>{bits}u");
    }
    let style = term.cursor_style();
    let shape = match style.shape {
        CursorShape::Underline => 4,
        CursorShape::Beam => 6,
        _ => 2,
    };
    let _ = write!(out.out, "\x1b[{} q", shape - style.blinking as u8);
    if !mode.contains(TermMode::SHOW_CURSOR) {
        out.push("\x1b[?25l");
    }
    out.out.into_bytes()
}

fn is_blank(cell: &Cell) -> bool {
    let visible = Flags::INVERSE | Flags::ALL_UNDERLINES | Flags::STRIKEOUT | Flags::WIDE_CHAR_SPACER;
    matches!(cell.c, ' ' | '\t')
        && cell.bg == Color::Named(NamedColor::Background)
        && !cell.flags.intersects(visible)
        && cell.hyperlink().is_none()
}

struct Writer {
    out: String,
    /// The style in effect.
    pen: Cell,
}

impl Writer {
    fn push(&mut self, s: &str) {
        self.out.push_str(s);
    }

    fn cell(&mut self, cell: &Cell) {
        if cell.flags.intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER) {
            return;
        }
        self.style(cell);
        // A cell holds the tab that skipped it, but takes one column.
        self.out.push(if cell.c == '\t' { ' ' } else { cell.c });
        self.out.extend(cell.zerowidth().into_iter().flatten());
    }

    fn style(&mut self, cell: &Cell) {
        let style = Flags::INVERSE
            | Flags::BOLD
            | Flags::ITALIC
            | Flags::DIM
            | Flags::HIDDEN
            | Flags::STRIKEOUT
            | Flags::ALL_UNDERLINES;
        let look = |c: &Cell| (c.fg, c.bg, c.flags & style, c.underline_color());
        if cell.hyperlink() != self.pen.hyperlink() {
            let link = cell.hyperlink();
            let (id, uri) = link.as_ref().map_or(("", ""), |l| (l.id(), l.uri()));
            let id = if id.is_empty() { String::new() } else { format!("id={id}") };
            let _ = write!(self.out, "\x1b]8;{id};{uri}\x1b\\");
        }
        if look(cell) != look(&self.pen) {
            self.push("\x1b[0");
            let flags = [
                (Flags::BOLD, "1"),
                (Flags::DIM, "2"),
                (Flags::ITALIC, "3"),
                (Flags::UNDERLINE, "4"),
                (Flags::DOUBLE_UNDERLINE, "4:2"),
                (Flags::UNDERCURL, "4:3"),
                (Flags::DOTTED_UNDERLINE, "4:4"),
                (Flags::DASHED_UNDERLINE, "4:5"),
                (Flags::INVERSE, "7"),
                (Flags::HIDDEN, "8"),
                (Flags::STRIKEOUT, "9"),
            ];
            for (_, code) in flags.iter().filter(|(f, _)| cell.flags.contains(*f)) {
                let _ = write!(self.out, ";{code}");
            }
            self.color(cell.fg, 30);
            self.color(cell.bg, 40);
            if let Some(color) = cell.underline_color() {
                self.color(color, 50);
            }
            self.push("m");
        }
        self.pen = cell.clone();
    }

    /// `base`: 30 for the text, 40 for the background, 50 for underlines.
    fn color(&mut self, color: Color, base: usize) {
        let _ = match color {
            Color::Spec(c) => write!(self.out, ";{};2;{};{};{}", base + 8, c.r, c.g, c.b),
            Color::Indexed(i) => write!(self.out, ";{};5;{i}", base + 8),
            Color::Named(name) => match name as usize {
                i @ 0..8 if base < 50 => write!(self.out, ";{}", base + i),
                i @ 8..16 if base < 50 => write!(self.out, ";{}", base + 60 + i - 8),
                i @ 0..16 => write!(self.out, ";{};5;{i}", base + 8),
                _ => Ok(()), // the default, set by the reset
            },
        };
    }
}

/// How many bytes at the end of `bytes` are the start of an escape sequence or
/// character that continues in the next read. Cutting there means that anyone
/// can start watching between two reads.
pub(crate) fn incomplete_tail(bytes: &[u8]) -> usize {
    /// A longer "sequence" is a string (an image, a paste): not held back.
    const MAX: usize = 4096;
    let from = bytes.len().saturating_sub(MAX);
    if let Some(i) = bytes[from..].iter().rposition(|&b| b == 0x1b) {
        let sequence = &bytes[from + i..];
        let ends = match sequence.get(1) {
            None => false,
            Some(b'[') => sequence[2..].iter().any(|b| (0x40..=0x7e).contains(b)),
            Some(b']' | b'P' | b'X' | b'^' | b'_') => sequence.contains(&7),
            Some(0x20..=0x2f) => sequence[2..].iter().any(|b| !(0x20..=0x2f).contains(b)),
            Some(_) => true,
        };
        if !ends {
            return sequence.len();
        }
    }
    // A cut UTF-8 character: a leading byte with too few bytes after it.
    for n in 1..=bytes.len().min(3) {
        let need = match bytes[bytes.len() - n] {
            0x80..=0xbf => continue,
            0xc0..=0xdf => 2,
            0xe0..=0xef => 3,
            0xf0..=0xf7 => 4,
            _ => 0,
        };
        return if n < need { n } else { 0 };
    }
    0
}

#[cfg(test)]
mod tests {
    use super::incomplete_tail;
    use crate::{Emulator, GridSize, Palette};

    fn copy(input: &str, history: usize) -> (Emulator, Emulator) {
        let size = GridSize::new(20, 5);
        let mut original = Emulator::new(size, Palette::DARK, 100);
        original.feed(input.as_bytes());
        let mut copy = Emulator::new(size, Palette::DARK, 100);
        copy.feed(&original.dump(history));
        (original, copy)
    }

    #[track_caller]
    fn check(input: &str) {
        let (mut original, mut copy) = copy(input, 100);
        assert_eq!(copy.frame(true), original.frame(true), "{input:?}");
        // What follows must look the same too.
        for more in ["x", "\x1b[Kñ", "\r\n\r\n\r\n\r\nfin", "\x1b[2J\x1b[Hy"] {
            original.feed(more.as_bytes());
            copy.feed(more.as_bytes());
            assert_eq!(copy.frame(true), original.frame(true), "{input:?} then {more:?}");
        }
        for key in ["up", "enter", "a"] {
            let mods = crate::Mods { ctrl: true, ..Default::default() };
            assert_eq!(copy.key(key, mods), original.key(key, mods), "{input:?}");
        }
        assert_eq!(copy.paste("a\nb"), original.paste("a\nb"));
        assert_eq!(copy.wants_mouse(), original.wants_mouse());
    }

    #[test]
    fn copies_the_screen() {
        check("");
        check("hola\r\n\r\nchau ");
        check("\x1b[1;31mrojo\x1b[0m \x1b[48;2;1;2;3mfondo\x1b[0m \x1b[4:3;58;5;9mcurly");
        check("\x1b[7m inverso \x1b[0m\r\n\x1b[92;103mclaro\x1b[2;3;9m más");
        check("una línea larga que ocupa más de un renglón\r\nñ 日本 e\u{301}");
        check("0123456789012345678日本"); // a wide character that wraps
        check("1\r\n2\r\n3\r\n4\r\n5\r\n6\r\n7\r\n8");
        check("a\tb\r\n\x1b]8;;https://a.dev\x1b\\link\x1b]8;;\x1b\\ x");
        check("\x1b[?1049h\x1b[2;3Hhola\x1b[?25l\x1b[?1h\x1b[?2004h\x1b[?1002h\x1b[?1006h\x1b[>5u");
        check("\x1b[?7l\x1b[44m\x1b[2J\x1b[3;4H\x1b[5 qazul");
        check("\x1b]11;#102030\x07hola\x1b]4;1;#ff0000\x07\x1b[31mr");
    }

    #[test]
    fn limits_the_history() {
        let (_, copy) = copy(&"x\r\n".repeat(50), 7);
        assert_eq!(copy.frame(true).history, 7);
    }

    #[test]
    fn finds_cut_sequences() {
        for (text, tail) in [
            ("hola", 0),
            ("", 0),
            ("a\x1b", 1),
            ("a\x1b[3", 3),
            ("a\x1b[31m", 0),
            ("a\x1b[31mb", 0),
            ("\x1b]2;tit", 7),
            ("\x1b]2;tit\x07", 0),
            ("\x1b]2;tit\x1b\\", 0),
            ("\x1b(", 2),
            ("\x1b(B", 0),
            ("\x1bM", 0),
            ("ñ", 0),
        ] {
            assert_eq!(incomplete_tail(text.as_bytes()), tail, "{text:?}");
        }
        assert_eq!(incomplete_tail(&"añ".as_bytes()[..2]), 1);
        assert_eq!(incomplete_tail(&"日".as_bytes()[..2]), 2);
        assert_eq!(incomplete_tail(&"😀".as_bytes()[..3]), 3);
        assert_eq!(incomplete_tail(&[b"\x1b]".to_vec(), vec![b'x'; 9000]].concat()), 0);
    }
}

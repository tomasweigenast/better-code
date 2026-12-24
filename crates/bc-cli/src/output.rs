//! What commands print and ask.

use std::io::{self, BufRead, ErrorKind, IsTerminal, Write};

use anyhow::Result;
use bc_proto::{Millis, Size};
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

/// The exit code of a command that stopped waiting for something that can
/// still happen.
pub const NOT_YET: u8 = 3;

/// Prints to the standard output. A reader that left (`bcode ls | head`) is fine.
pub fn print(text: &str) -> Result<()> {
    print_more(text).map(drop)
}

/// Like [`print`], and tells whether there is still somebody reading.
pub fn print_more(text: &str) -> Result<bool> {
    let mut out = io::stdout().lock();
    match out.write_all(text.as_bytes()).and_then(|()| out.flush()) {
        Ok(()) => Ok(true),
        Err(e) if e.kind() == ErrorKind::BrokenPipe => Ok(false),
        Err(e) => Err(e.into()),
    }
}

/// Prints a text that somebody wrote, ending its last line.
pub fn print_text(text: &str) -> Result<()> {
    print(&format!("{}\n", visible(text.trim_end())))
}

pub fn print_json(value: &impl serde::Serialize) -> Result<()> {
    print(&format!("{}\n", serde_json::to_string_pretty(value)?))
}

/// Tells how things go, apart from what the command prints. It doesn't matter
/// if nobody can read it.
pub fn say(text: &str) {
    let _ = writeln!(io::stderr(), "{}", visible(text));
}

/// Without the characters that would do something to the terminal.
pub fn visible(text: &str) -> String {
    text.chars().filter(|c| !c.is_control() || matches!(c, '\n' | '\t')).collect()
}

/// Asks on the terminal. Just Enter means `default`.
pub fn confirm(question: &str, default: bool) -> Result<bool> {
    let choices = if default { "[Y/n]" } else { "[y/N]" };
    let mut err = io::stderr().lock();
    write!(err, "{question} {choices} ")?;
    err.flush()?;
    let mut answer = String::new();
    if io::stdin().lock().read_line(&mut answer)? == 0 {
        writeln!(err)?;
        return Ok(false);
    }
    Ok(match answer.trim().to_lowercase().as_str() {
        "" => default,
        answer => matches!(answer, "y" | "yes"),
    })
}

/// Whether there is someone in front to attach a session to.
pub fn interactive() -> bool {
    io::stdin().is_terminal() && io::stdout().is_terminal()
}

/// The size of the terminal on the standard output, if it is one.
#[cfg(unix)]
pub fn terminal_size() -> Option<Size> {
    // SAFETY: the kernel fills the struct, which has no invalid values.
    let size = unsafe {
        let mut size: libc::winsize = std::mem::zeroed();
        (libc::ioctl(libc::STDOUT_FILENO, libc::TIOCGWINSZ, &mut size) == 0).then_some(size)?
    };
    (size.ws_col > 0 && size.ws_row > 0).then(|| Size {
        cols: size.ws_col,
        rows: size.ws_row,
        cell_width: size.ws_xpixel / size.ws_col,
        cell_height: size.ws_ypixel / size.ws_row,
    })
}

#[cfg(not(unix))]
pub fn terminal_size() -> Option<Size> {
    None
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Style {
    Plain,
    Dim,
    Attention,
    Active,
}

pub struct Cell {
    text: String,
    style: Style,
}

impl Cell {
    pub fn new(text: impl Into<String>, style: Style) -> Self {
        // Titles come from programs: nothing in them may move the cursor.
        let text = text.into().replace(char::is_control, " ");
        Self { text, style }
    }
}

impl<T: Into<String>> From<T> for Cell {
    fn from(text: T) -> Self {
        Self::new(text, Style::Plain)
    }
}

/// Prints aligned columns, fitted to the terminal if the output is one.
pub fn print_table<const N: usize>(head: [&str; N], rows: Vec<[Cell; N]>) -> Result<()> {
    let width = terminal_size().filter(|_| io::stdout().is_terminal()).map(|s| s.cols as usize);
    print(&table(head, rows, width, color()))
}

/// Prints aligned columns without cutting any: for a last one that has to be
/// read whole.
pub fn print_whole_table<const N: usize>(head: [&str; N], rows: Vec<[Cell; N]>) -> Result<()> {
    print(&table(head, rows, None, color()))
}

fn color() -> bool {
    io::stdout().is_terminal() && std::env::var_os("NO_COLOR").is_none_or(|v| v.is_empty())
}

const GAP: usize = 2;
/// Columns are not made narrower than this to fit the terminal.
const MIN_COLUMN: usize = 4;

fn table<const N: usize>(head: [&str; N], rows: Vec<[Cell; N]>, width: Option<usize>, color: bool) -> String {
    let head = head.map(|h| Cell::new(h, Style::Dim));
    let rows: Vec<_> = std::iter::once(head).chain(rows).collect();
    let mut widths = [0; N];
    for row in &rows {
        for (width, cell) in widths.iter_mut().zip(row) {
            *width = (*width).max(cell.text.width());
        }
    }
    if let Some(total) = width {
        let room = total.saturating_sub(GAP * (N - 1));
        // The widest column gives way first: it is the one with free text.
        while widths.iter().sum::<usize>() > room {
            let widest = widths.iter_mut().max().expect("a table has columns");
            if *widest <= MIN_COLUMN {
                break;
            }
            *widest -= 1;
        }
    }
    let mut out = String::new();
    for row in &rows {
        let mut line = String::new();
        let mut blank = 0;
        for (cell, width) in row.iter().zip(widths) {
            let text = truncate(&cell.text, width);
            let used = text.width();
            if used > 0 {
                line.extend(std::iter::repeat_n(' ', blank));
                blank = 0;
                match cell.style {
                    _ if !color => line.push_str(&text),
                    Style::Plain => line.push_str(&text),
                    Style::Dim => line.extend(["\x1b[2m", &text, "\x1b[0m"]),
                    Style::Attention => line.extend(["\x1b[33m", &text, "\x1b[0m"]),
                    Style::Active => line.extend(["\x1b[32m", &text, "\x1b[0m"]),
                }
            }
            blank += width - used + GAP;
        }
        out.push_str(&line);
        out.push('\n');
    }
    out
}

fn truncate(text: &str, width: usize) -> String {
    if text.width() <= width {
        return text.into();
    }
    let mut out = String::new();
    let mut used = 1; // the ellipsis
    for c in text.chars() {
        used += c.width().unwrap_or(0);
        if used > width {
            break;
        }
        out.push(c);
    }
    out.push('…');
    out
}

/// A duration in its biggest unit, e.g. "3h".
pub fn age(millis: Millis) -> String {
    let seconds = millis.max(0) / 1000;
    match seconds {
        0..60 => format!("{seconds}s"),
        60..3600 => format!("{}m", seconds / 60),
        3600..86400 => format!("{}h", seconds / 3600),
        _ => format!("{}d", seconds / 86400),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rows() -> Vec<[Cell; 3]> {
        vec![
            ["a".into(), Cell::new("waiting", Style::Attention), "日本語 text".into()],
            ["long id".into(), "".into(), "x".into()],
            ["b".into(), "idle".into(), "".into()],
        ]
    }

    #[test]
    fn aligns_columns() {
        let text = table(["ID", "STATE", "LABEL"], rows(), None, false);
        let expected = "\
ID       STATE    LABEL
a        waiting  日本語 text
long id           x
b        idle
";
        assert_eq!(text, expected);
    }

    #[test]
    fn fits_the_terminal() {
        for width in 18..40 {
            for line in table(["ID", "STATE", "LABEL"], rows(), Some(width), false).lines() {
                assert!(line.width() <= width, "{width}: {line:?}");
            }
        }
        let text = table(["ID", "STATE", "LABEL"], rows(), Some(25), false);
        assert!(text.contains("日本語…"), "{text}");
        // Too narrow for anything: it still says something.
        assert!(table(["ID", "STATE", "LABEL"], rows(), Some(1), false).contains("lon…"));
    }

    #[test]
    fn colors_do_not_count_as_width() {
        let text = table(["A", "B"], vec![[Cell::new("x", Style::Attention), "y".into()]], Some(80), true);
        assert_eq!(text, "\x1b[2mA\x1b[0m  \x1b[2mB\x1b[0m\n\x1b[33mx\x1b[0m  y\n");
    }

    #[test]
    fn control_characters_are_not_printed() {
        assert_eq!(Cell::from("a\x1b[2Jb\nc").text, "a [2Jb c");
    }

    #[test]
    fn texts_keep_their_lines_but_no_other_control_characters() {
        assert_eq!(visible("a\r\n\tb\x1b[2J\u{9b}1m ñ\x07"), "a\n\tb[2J1m ñ");
    }

    #[test]
    fn ages() {
        let cases = [(-5, "0s"), (59_999, "59s"), (60_000, "1m"), (7_200_000, "2h"), (200_000_000, "2d")];
        for (millis, text) in cases {
            assert_eq!(age(millis), text);
        }
    }
}

//! What a UI needs to paint one screen: merged runs instead of cells.

use alacritty_terminal::event::EventListener;
use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::term::cell::{Cell, Flags};
use alacritty_terminal::term::color::Colors;
use alacritty_terminal::term::{Term, point_to_viewport};
use alacritty_terminal::vte::ansi::{Color, CursorShape as VteCursorShape, NamedColor};

use crate::blocks;
use crate::palette::{Palette, Rgb};

#[derive(Clone, Debug, PartialEq)]
pub struct Frame {
    pub cols: usize,
    pub rows: Vec<Row>,
    pub background: Rgb,
    /// `None` when hidden or scrolled out of view.
    pub cursor: Option<Cursor>,
    /// Lines scrolled back from the bottom.
    pub display_offset: usize,
    pub history: usize,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Row {
    /// Backgrounds that differ from the default one.
    pub fills: Vec<Fill>,
    pub runs: Vec<TextRun>,
    /// Block element characters: (column, character, color).
    pub blocks: Vec<(usize, char, Rgb)>,
    /// The selected columns (start, end), if any.
    pub selection: Option<(usize, usize)>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Fill {
    pub col: usize,
    pub cells: usize,
    pub color: Rgb,
}

/// Text in consecutive cells with one style. A wide character is always a run
/// of its own, so every other run has exactly one cell per base character.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TextRun {
    pub col: usize,
    pub cells: usize,
    /// One character that takes two cells.
    pub wide: bool,
    pub text: String,
    pub color: Rgb,
    pub bold: bool,
    pub italic: bool,
    pub strikethrough: bool,
    pub underline: Option<(Underline, Rgb)>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Underline {
    Straight,
    Curly,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cursor {
    pub col: usize,
    pub row: usize,
    pub wide: bool,
    pub shape: CursorShape,
    pub color: Rgb,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CursorShape {
    Block,
    Hollow,
    Underline,
    Beam,
}

struct Style {
    fg: Rgb,
    bg: Option<Rgb>,
}

fn style(cell: &Cell, palette: &Palette, colors: &Colors) -> Style {
    let flags = cell.flags;
    let mut fg = if flags.contains(Flags::DIM) {
        palette.dimmed(cell.fg, colors)
    } else {
        palette.resolve(cell.fg, colors)
    };
    let default_bg = cell.bg == Color::Named(NamedColor::Background);
    let mut bg = (!default_bg).then(|| palette.resolve(cell.bg, colors));
    if flags.contains(Flags::INVERSE) {
        let old = fg;
        fg = bg.unwrap_or_else(|| palette.resolve(cell.bg, colors));
        bg = Some(old);
    }
    Style { fg, bg }
}

pub(crate) fn build<T: EventListener>(term: &Term<T>, palette: &Palette, focused: bool) -> Frame {
    let content = term.renderable_content();
    let (cols, lines) = (term.columns(), term.screen_lines());
    let offset = content.display_offset;
    let colors = content.colors;

    let cursor = point_to_viewport(offset, content.cursor.point).filter(|p| p.line < lines).and_then(|p| {
        let shape = match content.cursor.shape {
            VteCursorShape::Hidden => return None,
            _ if !focused => CursorShape::Hollow,
            VteCursorShape::Block => CursorShape::Block,
            VteCursorShape::HollowBlock => CursorShape::Hollow,
            VteCursorShape::Underline => CursorShape::Underline,
            VteCursorShape::Beam => CursorShape::Beam,
        };
        Some(Cursor {
            col: p.column.0,
            row: p.line,
            wide: term.grid()[content.cursor.point].flags.contains(Flags::WIDE_CHAR),
            shape,
            color: palette.resolve(Color::Named(NamedColor::Cursor), colors),
        })
    });
    let background = palette.resolve(Color::Named(NamedColor::Background), colors);

    let mut rows = vec![Row::default(); lines];
    for cell in content.display_iter {
        let Some(point) = point_to_viewport(offset, cell.point) else { continue };
        let (row_index, col) = (point.line, point.column.0);
        let Some(row) = rows.get_mut(row_index) else { continue };
        if content.selection.is_some_and(|s| s.contains(cell.point)) {
            match &mut row.selection {
                Some((_, end)) => *end = col + 1,
                None => row.selection = Some((col, col + 1)),
            }
        }
        let flags = cell.flags;
        let Style { mut fg, bg } = style(cell.cell, palette, colors);
        if let Some(color) = bg {
            match row.fills.last_mut() {
                Some(f) if f.color == color && f.col + f.cells == col => f.cells += 1,
                _ => row.fills.push(Fill { col, cells: 1, color }),
            }
        }
        if flags.intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER | Flags::HIDDEN) {
            continue;
        }
        // The character under a solid block cursor shows through it.
        if cursor.is_some_and(|c| c.shape == CursorShape::Block && c.row == row_index && c.col == col) {
            fg = bg.unwrap_or(background);
        }
        let c = cell.c;
        if blocks::block(c).is_some() {
            row.blocks.push((col, c, fg));
            continue;
        }
        let underline = if flags.contains(Flags::UNDERCURL) {
            Some(Underline::Curly)
        } else if flags.intersects(Flags::ALL_UNDERLINES) || cell.hyperlink().is_some() {
            Some(Underline::Straight)
        } else {
            None
        }
        .map(|kind| (kind, cell.underline_color().map_or(fg, |c| palette.resolve(c, colors))));
        let strikethrough = flags.contains(Flags::STRIKEOUT);
        let blank = c == ' ' || c == '\t';
        if blank && underline.is_none() && !strikethrough {
            // Kept only inside a run, so words of a sentence stay together;
            // `trim` drops the ones left at the end.
            if let Some(run) = row.runs.last_mut()
                && run.col + run.cells == col
                && run.underline.is_none()
                && !run.strikethrough
                && !run.wide
            {
                run.text.push(' ');
                run.cells += 1;
            }
            continue;
        }
        let wide = flags.contains(Flags::WIDE_CHAR);
        let (bold, italic) = (flags.contains(Flags::BOLD), flags.contains(Flags::ITALIC));
        let joins = !wide
            && row.runs.last().is_some_and(|r| {
                r.col + r.cells == col
                    && !r.wide
                    && (r.color, r.bold, r.italic, r.strikethrough, r.underline)
                        == (fg, bold, italic, strikethrough, underline)
            });
        if !joins {
            row.runs.push(TextRun {
                col,
                cells: 0,
                wide,
                text: String::new(),
                color: fg,
                bold,
                italic,
                strikethrough,
                underline,
            });
        }
        let run = row.runs.last_mut().expect("just pushed");
        run.text.push(if blank { ' ' } else { c });
        run.text.extend(cell.zerowidth().into_iter().flatten());
        run.cells += if wide { 2 } else { 1 };
    }
    for run in rows.iter_mut().flat_map(|r| &mut r.runs) {
        if run.underline.is_none() && !run.strikethrough {
            let kept = run.text.trim_end_matches(' ').len();
            run.cells -= run.text.len() - kept;
            run.text.truncate(kept);
        }
    }
    Frame { cols, rows, background, cursor, display_offset: offset, history: term.history_size() }
}

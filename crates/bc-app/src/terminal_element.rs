//! Paints a terminal frame.

use bc_term::{Cursor, CursorShape, Frame, GridSize, Rgb, Underline, block};
use gpui_kit::*;

use crate::appearance;
use crate::terminal_view::TerminalView;

const FONT: &str = "Menlo";
const FONT_SIZE: Pixels = px(13.);
const SELECTION: u32 = 0x5b8def55;

/// The size of a cell and the font it comes from.
#[derive(Clone, Copy, Debug)]
pub struct Metrics {
    pub cell: Size<Pixels>,
}

impl Metrics {
    fn measure(window: &Window) -> Self {
        let text = window.text_system();
        let font = text.resolve_font(&terminal_font());
        let height = text.ascent(font, FONT_SIZE) + text.descent(font, FONT_SIZE).abs();
        // Whole device pixels, or rows blur and leave seams between fills.
        let scale = window.scale_factor();
        let height = px((height.as_f32() * scale).ceil() / scale);
        Self { cell: size(text.layout_width(font, FONT_SIZE, 'm'), height) }
    }
}

fn terminal_font() -> Font {
    // Ligatures would break the one-character-per-cell grid.
    Font { features: FontFeatures::disable_ligatures(), ..font(FONT) }
}

fn color(c: Rgb) -> Hsla {
    rgb((c.0 as u32) << 16 | (c.1 as u32) << 8 | c.2 as u32).into()
}

pub struct TerminalElement {
    view: Entity<TerminalView>,
    focus: FocusHandle,
}

impl TerminalElement {
    pub fn new(view: Entity<TerminalView>, focus: FocusHandle) -> Self {
        Self { view, focus }
    }
}

pub struct Prepared {
    frame: Frame,
    metrics: Metrics,
    /// Shaped text and the cell it starts at.
    lines: Vec<(usize, usize, ShapedLine)>,
    composing: Option<(usize, usize, usize, ShapedLine)>,
    hitbox: Hitbox,
}

impl Element for TerminalElement {
    type RequestLayoutState = ();
    type PrepaintState = Prepared;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        let mut style = Style::default();
        style.size.width = relative(1.).into();
        style.size.height = relative(1.).into();
        (window.request_layout(style, [], cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) -> Prepared {
        let metrics = Metrics::measure(window);
        let focused = self.focus.is_focused(window) && window.is_window_active();
        let scale = window.scale_factor();
        let palette = appearance::palette(cx);
        let (frame, composing) = self.view.update(cx, |view, cx| {
            view.layout = Some((bounds, metrics));
            let cells = |space: Pixels, cell: Pixels| (space / cell).floor().clamp(2., 1000.) as u16;
            let size = GridSize {
                cols: cells(bounds.size.width, metrics.cell.width),
                rows: cells(bounds.size.height, metrics.cell.height),
                cell_width: (metrics.cell.width.as_f32() * scale).round() as u16,
                cell_height: (metrics.cell.height.as_f32() * scale).round() as u16,
            };
            view.measured(size, cx);
            // Here, as it may have changed while the view was hidden.
            view.terminal.set_palette(palette);
            (view.terminal.lock().frame(focused), view.composing.clone())
        });

        let text_system = window.text_system().clone();
        let base = terminal_font();
        let shape = |text: &str, run: TextRun, wide: bool| {
            // Glyphs go exactly on the grid whatever the font's advance is,
            // e.g. for characters that come from a fallback font.
            let width = metrics.cell.width * if wide { 2. } else { 1. };
            text_system.shape_line(text.to_owned().into(), FONT_SIZE, &[run], Some(width))
        };
        let mut lines = Vec::new();
        for (row_index, row) in frame.rows.iter().enumerate() {
            for run in &row.runs {
                let style = TextRun {
                    len: run.text.len(),
                    font: Font {
                        weight: if run.bold { FontWeight::BOLD } else { FontWeight::NORMAL },
                        style: if run.italic { FontStyle::Italic } else { FontStyle::Normal },
                        ..base.clone()
                    },
                    color: color(run.color),
                    background_color: None,
                    underline: run.underline.map(|(kind, c)| UnderlineStyle {
                        thickness: px(1.),
                        color: Some(color(c)),
                        wavy: kind == Underline::Curly,
                    }),
                    strikethrough: run
                        .strikethrough
                        .then(|| StrikethroughStyle { thickness: px(1.), color: Some(color(run.color)) }),
                };
                lines.push((run.col, row_index, shape(&run.text, style, run.wide)));
            }
        }
        // At the cursor even when the program hides it, as input goes there.
        let composing = composing.map(|text| {
            let (col, row) = frame.cursor.map_or((0, 0), |c| (c.col, c.row));
            let style = TextRun {
                len: text.len(),
                font: base.clone(),
                color: color(palette.foreground),
                background_color: None,
                underline: Some(UnderlineStyle { thickness: px(1.), color: None, wavy: false }),
                strikethrough: None,
            };
            (col, row, text.chars().count(), shape(&text, style, false))
        });
        let hitbox = window.insert_hitbox(bounds, HitboxBehavior::Normal);
        Prepared { frame, metrics, lines, composing, hitbox }
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        prepared: &mut Prepared,
        window: &mut Window,
        cx: &mut App,
    ) {
        window.handle_input(&self.focus, ElementInputHandler::new(bounds, self.view.clone()), cx);
        window.set_cursor_style(CursorStyle::IBeam, &prepared.hitbox);
        self.listen(prepared.hitbox.clone(), window);

        let cell = prepared.metrics.cell;
        let scale = window.scale_factor();
        // Edges on device pixels, computed from the grid and not from sizes,
        // so that neighbors share them.
        let snap = |v: Pixels| px((v.as_f32() * scale).round() / scale);
        let rect = |x0: f32, y0: f32, x1: f32, y1: f32| {
            Bounds::from_corners(
                point(snap(bounds.left() + cell.width * x0), snap(bounds.top() + cell.height * y0)),
                point(snap(bounds.left() + cell.width * x1), snap(bounds.top() + cell.height * y1)),
            )
        };
        let cells = |col: usize, row: usize, n: usize| {
            rect(col as f32, row as f32, (col + n) as f32, row as f32 + 1.)
        };
        let origin = |col: usize, row: usize| {
            point(bounds.left() + cell.width * col as f32, snap(bounds.top() + cell.height * row as f32))
        };

        window.with_content_mask(Some(ContentMask { bounds }), |window| {
            let frame = &prepared.frame;
            window.paint_quad(fill(bounds, color(frame.background)));
            for (y, row) in frame.rows.iter().enumerate() {
                for f in &row.fills {
                    window.paint_quad(fill(cells(f.col, y, f.cells), color(f.color)));
                }
                for &(col, c, fg) in &row.blocks {
                    let Some(shape) = block(c) else { continue };
                    let (x, y) = (col as f32, y as f32);
                    for (dx, dy, w, h) in shape.rects {
                        let quad = rect(x + dx, y + dy, x + dx + w, y + dy + h);
                        window.paint_quad(fill(quad, color(fg).opacity(shape.alpha)));
                    }
                }
                if let Some((start, end)) = row.selection {
                    window.paint_quad(fill(cells(start, y, end - start), rgba(SELECTION)));
                }
            }
            if let Some(cursor) = frame.cursor {
                paint_cursor(cursor, cells(cursor.col, cursor.row, if cursor.wide { 2 } else { 1 }), window);
            }
            for (col, row, line) in &prepared.lines {
                let _ = line.paint(origin(*col, *row), cell.height, TextAlign::Left, None, window, cx);
            }
            if let Some((col, row, n, line)) = &prepared.composing {
                window.paint_quad(fill(cells(*col, *row, *n), color(frame.background)));
                let _ = line.paint(origin(*col, *row), cell.height, TextAlign::Left, None, window, cx);
            }
        });
    }
}

fn paint_cursor(cursor: Cursor, area: Bounds<Pixels>, window: &mut Window) {
    let c = color(cursor.color);
    let thin = px(2.);
    match cursor.shape {
        CursorShape::Block => window.paint_quad(fill(area, c)),
        CursorShape::Hollow => window.paint_quad(outline(area, c, BorderStyle::Solid)),
        CursorShape::Beam => {
            window.paint_quad(fill(Bounds::new(area.origin, size(thin, area.size.height)), c))
        }
        CursorShape::Underline => window.paint_quad(fill(
            Bounds::new(point(area.left(), area.bottom() - thin), size(area.size.width, thin)),
            c,
        )),
    }
}

impl TerminalElement {
    /// Mouse listeners are on the window, not the element, so that a drag
    /// continues outside of the terminal.
    fn listen(&self, hitbox: Hitbox, window: &mut Window) {
        let (view, area) = (self.view.clone(), hitbox.clone());
        window.on_mouse_event(move |event: &MouseDownEvent, phase, window, cx| {
            if phase.bubble() && area.is_hovered(window) {
                view.update(cx, |view, cx| view.on_mouse_down(event, window, cx));
                cx.stop_propagation();
            }
        });
        let (view, area) = (self.view.clone(), hitbox.clone());
        window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
            if phase.bubble() {
                let inside = area.is_hovered(window);
                view.update(cx, |view, cx| view.on_mouse_move(event, inside, cx));
            }
        });
        let view = self.view.clone();
        window.on_mouse_event(move |event: &MouseUpEvent, phase, _, cx| {
            if phase.bubble() {
                view.update(cx, |view, cx| view.on_mouse_up(event, cx));
            }
        });
        let view = self.view.clone();
        window.on_mouse_event(move |event: &ScrollEvent, phase, window, cx| {
            if phase.bubble() && hitbox.is_hovered(window) {
                view.update(cx, |view, cx| view.on_scroll(event, cx));
                cx.stop_propagation();
            }
        });
    }
}

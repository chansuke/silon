use std::cell::Cell as StdCell;
use std::ops::Range;
use std::rc::Rc;

use gpui::{
    App, Bounds, Div, ElementId, FontStyle, FontWeight, Hsla, IntoElement, ParentElement, Pixels,
    Point, RenderOnce, Rgba, SharedString, Styled, StyledText, TextRun, UnderlineStyle, Window,
    canvas, div, font, point, prelude::FluentBuilder, px,
};
use silon_gpui::Dispatcher;

use crate::{Caret, Theme};

mod mouse;

pub use mouse::{GridButton, GridMouse, GridMouseKind, GridPixel};
use mouse::{MouseArea, Tracker};

/// A color that comes with the content, such as a terminal's SGR colors,
/// rather than from the theme.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rgb {
    pub r: u8,
    pub g: u8,
    pub b: u8,
}

impl From<Rgb> for Hsla {
    fn from(Rgb { r, g, b }: Rgb) -> Self {
        Rgba {
            r: f32::from(r) / 255.,
            g: f32::from(g) / 255.,
            b: f32::from(b) / 255.,
            a: 1.,
        }
        .into()
    }
}

/// A run of text with one style. Colors left out take the theme's.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Span {
    pub text: String,
    /// How many cells the whole text takes, when it is a single unit such
    /// as a wide character or a letter with combining marks. Otherwise
    /// each character takes one cell.
    pub cells: Option<usize>,
    pub fg: Option<Rgb>,
    pub bg: Option<Rgb>,
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
}

/// Lines of styled text on a grid of equal cells, with an optional block
/// cursor. Every column counts cells, whatever the width of the glyphs. For content whose colors are data, such as a
/// terminal screen.
#[derive(IntoElement)]
pub struct TextGrid {
    lines: Vec<Vec<Span>>,
    cursor: Option<(usize, usize)>,
    caret: Option<Caret>,
    fit: Option<Fit>,
    mouse: Option<(ElementId, bool, Dispatcher<GridMouse>)>,
    selection: Option<(GridPoint, GridPoint)>,
}

/// Columns and rows of a grid, and the size of a cell in whole pixels,
/// which programs that work in pixels need.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GridSize {
    pub cols: u16,
    pub rows: u16,
    pub cell_width: u16,
    pub cell_height: u16,
}

/// A cell, or the place on its left, depending on the use. Both numbers
/// are zero-based.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub struct GridPoint {
    pub row: usize,
    pub col: usize,
}

struct Fit {
    current: GridSize,
    on_fit: Dispatcher<GridSize>,
}

/// Line height as a multiple of the font size.
const LINE_HEIGHT: f32 = 1.3;

/// The width and height of `cell` rounded to whole pixels, at least one
/// each.
fn whole_pixels(cell: gpui::Size<Pixels>) -> (u16, u16) {
    // Saturates: NaN becomes 0, huge values u16::MAX.
    let whole = |length: Pixels| (f32::from(length).round() as u16).max(1);
    (whole(cell.width), whole(cell.height))
}

/// The columns and rows of `cell` that fit in `bounds`, at least one each.
fn cells_in(bounds: Bounds<Pixels>, cell: gpui::Size<Pixels>) -> GridSize {
    let count = |space: Pixels, step: Pixels| {
        let n = (f32::from(space) / f32::from(step).max(1.)).floor();
        // Saturates: NaN becomes 0, huge values u16::MAX.
        (n as u16).max(1)
    };
    let (cell_width, cell_height) = whole_pixels(cell);
    GridSize {
        cols: count(bounds.size.width, cell.width),
        rows: count(bounds.size.height, cell.height),
        cell_width,
        cell_height,
    }
}

impl TextGrid {
    pub fn new(lines: Vec<Vec<Span>>) -> Self {
        Self {
            lines,
            cursor: None,
            caret: None,
            fit: None,
            mouse: None,
            selection: None,
        }
    }

    /// Highlights the cells between `from` and `to`, in either order.
    pub fn selection(mut self, from: GridPoint, to: GridPoint) -> Self {
        self.selection = Some((from.min(to), from.max(to)));
        self
    }

    /// Dispatches what the mouse does over the grid. `id` keys what it
    /// remembers between events, such as the buttons held. Moves without a
    /// button are many, so they are left out unless `hover` is set.
    pub fn on_mouse(
        mut self,
        id: impl Into<ElementId>,
        hover: bool,
        on_mouse: Dispatcher<GridMouse>,
    ) -> Self {
        self.mouse = Some((id.into(), hover, on_mouse));
        self
    }

    /// Fills the space it is given and dispatches the columns and rows that
    /// fit there whenever they differ from `current`, the size the content
    /// was made for. A view learns its size this way, as an action after
    /// layout, instead of reading the window while it renders.
    pub fn fit(mut self, current: GridSize, on_fit: Dispatcher<GridSize>) -> Self {
        self.fit = Some(Fit { current, on_fit });
        self
    }

    /// Tells `caret` where the cursor is drawn.
    pub fn caret(mut self, caret: &Caret) -> Self {
        self.caret = Some(caret.clone());
        self
    }

    /// Draws a block cursor on `row`, `col` (zero-based).
    pub fn cursor(mut self, row: usize, col: usize) -> Self {
        self.cursor = Some((row, col));
        self
    }
}

/// How a piece of a line is drawn.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mark {
    Plain,
    Selected,
    Cursor,
}

/// Text that draws one way and starts on a cell of its own.
struct Piece<'a> {
    text: String,
    cells: usize,
    /// Whether the text is one unit, rather than a character per cell.
    unit: bool,
    style: &'a Span,
    mark: Mark,
}

/// Splits `line` into pieces: the cursor cell at `cursor`, the cells in
/// `selected`, and the rest. Only ASCII text shares a piece. Any other
/// character can come from a fallback font of another width, so it gets
/// its own cells and cannot push what follows. A cursor past the end pads
/// the line with spaces.
fn pieces(line: &[Span], cursor: Option<usize>, selected: Range<usize>) -> Vec<Piece<'_>> {
    static BLANK: Span = Span {
        text: String::new(),
        cells: None,
        fg: None,
        bg: None,
        bold: false,
        italic: false,
        underline: false,
    };
    let mark_of = |col: usize, cells: usize| {
        if cursor.is_some_and(|cursor| (col..col + cells).contains(&cursor)) {
            Mark::Cursor
        } else if selected.contains(&col) {
            Mark::Selected
        } else {
            Mark::Plain
        }
    };
    let mut out: Vec<Piece> = Vec::with_capacity(line.len() + 2);
    let mut col = 0;
    let mut push = |text: &str, cells: usize, unit: bool, style, joins: bool| {
        let mark = mark_of(col, cells);
        col += cells;
        match out.last_mut() {
            Some(last)
                if joins
                    && !last.unit
                    && last.mark == mark
                    && last.text.is_ascii()
                    && text.is_ascii() =>
            {
                last.text.push_str(text);
                last.cells += cells;
            }
            _ => out.push(Piece {
                text: text.to_owned(),
                cells,
                unit,
                style,
                mark,
            }),
        }
        col
    };
    let mut end = 0;
    for span in line {
        if let Some(cells) = span.cells {
            end = push(&span.text, cells, true, span, false);
            continue;
        }
        for (i, ch) in span.text.chars().enumerate() {
            end = push(ch.encode_utf8(&mut [0; 4]), 1, false, span, i > 0);
        }
    }
    if let Some(cursor) = cursor {
        for i in end..=cursor {
            push(" ", 1, false, &BLANK, i > end);
        }
    }
    out
}

/// The columns of `row` that `selection` covers.
fn selected_in(selection: Option<(GridPoint, GridPoint)>, row: usize) -> Range<usize> {
    match selection {
        Some((from, to)) if (from.row..=to.row).contains(&row) => {
            let start = if row == from.row { from.col } else { 0 };
            let end = if row == to.row { to.col } else { usize::MAX };
            start..end
        }
        _ => 0..0,
    }
}

/// The colors each mark draws with, besides the span's own.
#[derive(Clone, Copy)]
struct Palette {
    text: Hsla,
    cursor_fg: Hsla,
    cursor_bg: Hsla,
    selection: Hsla,
}

/// Draws `piece` in a box exactly as wide as its cells, so that the glyphs
/// have no say in where the next piece starts.
fn render_piece(
    piece: Piece,
    family: &SharedString,
    palette: Palette,
    cell: gpui::Size<Pixels>,
) -> Div {
    let style = piece.style;
    let mut piece_font = font(family.clone());
    if style.bold {
        piece_font.weight = FontWeight::BOLD;
    }
    if style.italic {
        piece_font.style = FontStyle::Italic;
    }
    let fg = style.fg.map_or(palette.text, Hsla::from);
    let (color, background) = match piece.mark {
        Mark::Cursor => (palette.cursor_fg, Some(palette.cursor_bg)),
        Mark::Selected => (fg, Some(palette.selection)),
        Mark::Plain => (fg, style.bg.map(Hsla::from)),
    };
    let run = TextRun {
        len: piece.text.len(),
        font: piece_font,
        color,
        background_color: None,
        underline: style.underline.then_some(UnderlineStyle {
            thickness: px(1.),
            color: None,
            wavy: false,
        }),
        strikethrough: None,
    };
    div()
        .flex_none()
        .w(cell.width * piece.cells as f32)
        .h(cell.height)
        // A glyph narrower than its cells, as CJK often is, sits mid-way.
        .when(piece.unit, |d| d.flex().justify_center())
        .when_some(background, |d, background| d.bg(background))
        .child(StyledText::new(piece.text).with_runs(vec![run]))
}

impl RenderOnce for TextGrid {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let mouse = self.mouse.map(|(id, hover, on_mouse)| {
            let tracker = window.use_keyed_state(id, cx, |_, _| Tracker::default());
            (tracker, hover, on_mouse)
        });
        let theme = Theme::of(cx);
        let family = theme.font_mono.clone();
        let size = theme.text_body;
        let palette = Palette {
            text: theme.colors.text,
            cursor_fg: theme.colors.background,
            cursor_bg: theme.colors.accent,
            selection: theme.colors.selection,
        };
        let text_system = window.text_system();
        let font_id = text_system.resolve_font(&font(family.clone()));
        let cell = gpui::size(
            text_system
                .advance(font_id, size, 'm')
                .map_or(size, |advance| advance.width),
            px((f32::from(size) * LINE_HEIGHT).round()),
        );

        let fills = self.fit.is_some();
        let rows = self.lines.len();
        let origin = Rc::new(StdCell::new(Point::default()));
        let caret = self
            .caret
            .zip(self.cursor)
            .filter(|(_, (row, _))| *row < rows);
        // Learns where the grid is, for what depends on it.
        let layout = canvas(
            {
                let origin = origin.clone();
                let fit = self.fit;
                move |bounds, _, cx| {
                    origin.set(bounds.origin);
                    if let Some((caret, (row, col))) = caret {
                        let at = point(cell.width * col as f32, cell.height * row as f32);
                        let size = gpui::size(px(1.), cell.height);
                        caret.set(Bounds::new(bounds.origin + at, size));
                    }
                    if let Some(Fit { current, on_fit }) = fit {
                        let fits = cells_in(bounds, cell);
                        if fits != current {
                            cx.defer(move |cx| on_fit.dispatch(fits, cx));
                        }
                    }
                }
            },
            |_, (), _, _| {},
        )
        .absolute()
        .size_full();
        let mouse = mouse.map(|(tracker, hover, on_mouse)| MouseArea {
            origin,
            cell,
            rows,
            hover,
            tracker,
            on_mouse,
        });
        let (cursor, selection) = (self.cursor, self.selection);
        let lines = self.lines.iter().enumerate().map(|(row, line)| {
            let col = cursor.and_then(|(r, c)| (r == row).then_some(c));
            div().flex().h(cell.height).whitespace_nowrap().children(
                pieces(line, col, selected_in(selection, row))
                    .into_iter()
                    .map(|piece| render_piece(piece, &family, palette, cell)),
            )
        });
        div()
            .relative()
            .flex()
            .flex_col()
            .when(fills, |d| d.size_full().overflow_hidden())
            .text_size(size)
            .line_height(cell.height)
            .child(layout)
            .when_some(mouse, |d, mouse| mouse.listen(d))
            .children(lines)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn span(text: &str) -> Span {
        Span {
            text: text.into(),
            ..Span::default()
        }
    }

    fn unit(text: &str, cells: usize) -> Span {
        Span {
            cells: Some(cells),
            ..span(text)
        }
    }

    /// The text, width and mark of each piece.
    fn split(
        line: &[Span],
        cursor: Option<usize>,
        selected: Range<usize>,
    ) -> Vec<(String, usize, Mark)> {
        pieces(line, cursor, selected)
            .into_iter()
            .map(|piece| (piece.text, piece.cells, piece.mark))
            .collect()
    }

    fn piece(text: &str, cells: usize, mark: Mark) -> (String, usize, Mark) {
        (text.into(), cells, mark)
    }

    use Mark::{Cursor, Plain, Selected};

    #[test]
    fn the_cursor_cell_is_a_piece_of_its_own_in_the_style_of_its_span() {
        let bold = Span {
            bold: true,
            ..span("cd")
        };
        let line = [span("ab"), bold, span("ef")];

        assert_eq!(
            split(&line, Some(3), 0..0),
            [
                piece("ab", 2, Plain),
                piece("c", 1, Plain),
                piece("d", 1, Cursor),
                piece("ef", 2, Plain),
            ]
        );
        let bold: Vec<bool> = pieces(&line, Some(3), 0..0)
            .iter()
            .map(|piece| piece.style.bold)
            .collect();
        assert_eq!(bold, [false, true, true, false]);
    }

    #[test]
    fn a_cursor_past_the_end_pads_the_line() {
        assert_eq!(
            split(&[span("ab")], Some(4), 0..0),
            [
                piece("ab", 2, Plain),
                piece("  ", 2, Plain),
                piece(" ", 1, Cursor)
            ]
        );
        assert_eq!(
            split(&[span("ab")], Some(2), 0..0),
            [piece("ab", 2, Plain), piece(" ", 1, Cursor)]
        );
        assert_eq!(split(&[], Some(0), 0..0), [piece(" ", 1, Cursor)]);
        assert_eq!(split(&[], None, 0..9), []);
    }

    #[test]
    fn only_ascii_shares_a_piece() {
        assert_eq!(
            split(&[span("ab─→cd")], None, 0..0),
            [
                piece("ab", 2, Plain),
                piece("─", 1, Plain),
                piece("→", 1, Plain),
                piece("cd", 2, Plain),
            ]
        );
    }

    #[test]
    fn a_unit_takes_its_cells_and_is_marked_as_a_whole() {
        let line = [unit("日", 2), unit("e\u{301}", 1), unit("a", 2), span("x")];
        let texts = |cursor, selected| split(&line, cursor, selected);

        for cursor in [0, 1] {
            assert_eq!(texts(Some(cursor), 0..0)[0], piece("日", 2, Cursor));
        }
        assert_eq!(
            texts(Some(5), 2..3),
            [
                piece("日", 2, Plain),
                piece("e\u{301}", 1, Selected),
                piece("a", 2, Plain),
                piece("x", 1, Cursor),
            ]
        );
    }

    #[test]
    fn a_selection_splits_spans_and_gives_way_to_the_cursor() {
        assert_eq!(
            split(&[span("abc"), span("def")], None, 1..4),
            [
                piece("a", 1, Plain),
                piece("bc", 2, Selected),
                piece("d", 1, Selected),
                piece("ef", 2, Plain),
            ]
        );
        assert_eq!(
            split(&[span("abcd")], Some(2), 0..usize::MAX),
            [
                piece("ab", 2, Selected),
                piece("c", 1, Cursor),
                piece("d", 1, Selected),
            ]
        );
    }

    #[test]
    fn a_selection_covers_whole_rows_between_its_ends() {
        let at = |row, col| GridPoint { row, col };
        let selection = Some((at(1, 3), at(3, 2)));

        assert_eq!(selected_in(selection, 0), 0..0);
        assert_eq!(selected_in(selection, 1), 3..usize::MAX);
        assert_eq!(selected_in(selection, 2), 0..usize::MAX);
        assert_eq!(selected_in(selection, 3), 0..2);
        assert_eq!(selected_in(selection, 4), 0..0);
        assert_eq!(selected_in(Some((at(2, 1), at(2, 4))), 2), 1..4);
        assert_eq!(selected_in(None, 0), 0..0);
    }

    #[test]
    fn the_cells_that_fit_round_down_and_never_reach_zero() {
        let bounds = |w: f32, h: f32| Bounds {
            origin: gpui::point(px(0.), px(0.)),
            size: gpui::size(px(w), px(h)),
        };
        let cell = gpui::size(px(8.4), px(18.));
        let cells = |bounds, cell| {
            let GridSize { cols, rows, .. } = cells_in(bounds, cell);
            (cols, rows)
        };

        assert_eq!(cells(bounds(840., 540.), cell), (100, 30));
        assert_eq!(cells(bounds(848.3, 557.), cell), (100, 30));
        assert_eq!(cells(bounds(3., 0.), cell), (1, 1));
        assert_eq!(
            cells(bounds(800., 540.), gpui::size(px(0.), px(0.))),
            (800, 540)
        );
    }

    #[test]
    fn cells_have_a_size_in_whole_pixels() {
        let bounds = Bounds {
            origin: gpui::point(px(0.), px(0.)),
            size: gpui::size(px(840.), px(540.)),
        };
        let size = cells_in(bounds, gpui::size(px(8.4), px(18.6)));

        assert_eq!((size.cell_width, size.cell_height), (8, 19));
        assert_eq!(whole_pixels(gpui::size(px(0.2), px(0.))), (1, 1));
    }

    #[gpui::test]
    fn the_caret_is_where_the_cursor_is_drawn(cx: &mut gpui::TestAppContext) {
        let cx = cx.add_empty_window();
        let mut caret_at = |cursor: Option<(usize, usize)>| {
            let caret = Caret::default();
            let lines = vec![vec![span("ab")], vec![unit("日", 2), unit("本", 2)]];
            let mut grid = TextGrid::new(lines).caret(&caret);
            if let Some((row, col)) = cursor {
                grid = grid.cursor(row, col);
            }
            let space = gpui::size(px(400.), px(300.));
            cx.draw(point(px(10.), px(20.)), space, |_, _| div().child(grid));
            caret.bounds()
        };
        // Cells are 8.4px by 18px with the test font.
        let mut check = |cursor, x: f32, y: f32| {
            let caret = caret_at(Some(cursor)).unwrap();
            assert!((f32::from(caret.left()) - x).abs() < 0.1, "{caret:?}");
            assert_eq!(caret.top(), px(y));
            assert_eq!(caret.size, gpui::size(px(1.), px(18.)));
        };
        check((0, 0), 10., 20.);
        check((0, 4), 43.6, 20.);
        // After a wide character.
        check((1, 2), 26.8, 38.);

        assert_eq!(caret_at(Some((2, 0))), None);
        assert_eq!(caret_at(None), None);
    }

    #[test]
    fn rgb_converts_to_the_same_color() {
        let color: Hsla = Rgb { r: 255, g: 0, b: 0 }.into();
        assert_eq!(
            Rgba::from(color),
            Rgba {
                r: 1.,
                g: 0.,
                b: 0.,
                a: 1.
            }
        );
    }
}

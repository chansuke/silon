use std::ops::Range;

use gpui::{
    App, Bounds, ElementId, FontStyle, FontWeight, Hsla, IntoElement, ParentElement, Pixels,
    RenderOnce, Rgba, SharedString, Styled, StyledText, TextRun, UnderlineStyle, Window, canvas,
    div, font, prelude::FluentBuilder, px,
};
use silon_gpui::Dispatcher;

use crate::{Caret, Theme};

mod mouse;

pub use mouse::{GridButton, GridMouse, GridMouseKind};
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
    pub fg: Option<Rgb>,
    pub bg: Option<Rgb>,
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
}

/// Lines of styled monospaced text, one column per character, with an
/// optional block cursor. For content whose colors are data, such as a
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

/// Columns and rows of a grid.
pub type GridSize = (u16, u16);

/// A place between characters: before the character at `col` on `row`,
/// both zero-based.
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

/// The columns and rows of `cell` that fit in `bounds`, at least one each.
fn cells_in(bounds: Bounds<Pixels>, cell: gpui::Size<Pixels>) -> GridSize {
    let count = |space: Pixels, step: Pixels| {
        let n = (f32::from(space) / f32::from(step).max(1.)).floor();
        // Saturates: NaN becomes 0, huge values u16::MAX.
        (n as u16).max(1)
    };
    (
        count(bounds.size.width, cell.width),
        count(bounds.size.height, cell.height),
    )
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

    /// Highlights the characters between `from` and `to`, in either order.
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

    /// Draws a block cursor on `row`, `col` (zero-based, in characters).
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

/// Splits `line` into pieces that each draw one way: the cursor cell at
/// `cursor`, the characters in `selected`, and the rest. A cursor past the
/// end pads the line with spaces.
fn mark(line: &[Span], cursor: Option<usize>, selected: Range<usize>) -> Vec<(Span, Mark)> {
    let mark_of = |col: usize| {
        if cursor == Some(col) {
            Mark::Cursor
        } else if selected.contains(&col) {
            Mark::Selected
        } else {
            Mark::Plain
        }
    };
    let len: usize = line.iter().map(|span| span.text.chars().count()).sum();
    let pad = cursor.filter(|&col| col >= len).map(|col| Span {
        text: " ".repeat(col + 1 - len),
        ..Span::default()
    });
    let mut out = Vec::with_capacity(line.len() + 2);
    let mut col = 0;
    for span in line.iter().chain(pad.as_ref()) {
        let mut piece = String::new();
        let mut piece_mark = mark_of(col);
        for ch in span.text.chars() {
            let here = mark_of(col);
            if here != piece_mark && !piece.is_empty() {
                let text = std::mem::take(&mut piece);
                out.push((
                    Span {
                        text,
                        ..span.clone()
                    },
                    piece_mark,
                ));
            }
            piece_mark = here;
            piece.push(ch);
            col += 1;
        }
        if !piece.is_empty() {
            out.push((
                Span {
                    text: piece,
                    ..span.clone()
                },
                piece_mark,
            ));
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

fn render_line(
    pieces: &[(Span, Mark)],
    family: &SharedString,
    palette: Palette,
) -> (SharedString, Vec<TextRun>) {
    let mut content = String::new();
    let mut runs = Vec::with_capacity(pieces.len());
    for (span, mark) in pieces {
        content.push_str(&span.text);
        let mut run_font = font(family.clone());
        if span.bold {
            run_font.weight = FontWeight::BOLD;
        }
        if span.italic {
            run_font.style = FontStyle::Italic;
        }
        let fg = span.fg.map_or(palette.text, Hsla::from);
        let (color, background) = match mark {
            Mark::Cursor => (palette.cursor_fg, Some(palette.cursor_bg)),
            Mark::Selected => (fg, Some(palette.selection)),
            Mark::Plain => (fg, span.bg.map(Hsla::from)),
        };
        runs.push(TextRun {
            len: span.text.len(),
            font: run_font,
            color,
            background_color: background,
            underline: span.underline.then_some(UnderlineStyle {
                thickness: px(1.),
                color: None,
                wavy: false,
            }),
            strikethrough: None,
        });
    }
    if content.is_empty() {
        // An empty line has no height; a space keeps the row.
        content.push(' ');
        runs.push(TextRun {
            len: 1,
            font: font(family.clone()),
            color: palette.text,
            background_color: None,
            underline: None,
            strikethrough: None,
        });
    }
    (content.into(), runs)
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
        let line_height = px((f32::from(size) * LINE_HEIGHT).round());
        let palette = Palette {
            text: theme.colors.text,
            cursor_fg: theme.colors.background,
            cursor_bg: theme.colors.accent,
            selection: theme.colors.selection,
        };
        let selection = self.selection;
        let measure = self.fit.map(|Fit { current, on_fit }| {
            let family = family.clone();
            canvas(
                move |bounds, window, cx| {
                    let text_system = window.text_system();
                    let font_id = text_system.resolve_font(&font(family));
                    let Ok(advance) = text_system.advance(font_id, size, 'm') else {
                        return;
                    };
                    let cell = gpui::size(advance.width, line_height);
                    let fits = cells_in(bounds, cell);
                    if fits != current {
                        cx.defer(move |cx| on_fit.dispatch(fits, cx));
                    }
                },
                |_, (), _, _| {},
            )
            .absolute()
            .size_full()
        });
        let lines: Vec<(StyledText, SharedString)> = self
            .lines
            .iter()
            .enumerate()
            .map(|(row, spans)| {
                let col = self.cursor.and_then(|(r, c)| (r == row).then_some(c));
                let pieces = mark(spans, col, selected_in(selection, row));
                let (content, runs) = render_line(&pieces, &family, palette);
                (StyledText::new(content.clone()).with_runs(runs), content)
            })
            .collect();
        let mouse = mouse.map(|(tracker, hover, on_mouse)| {
            let text_system = window.text_system();
            let font_id = text_system.resolve_font(&font(family.clone()));
            MouseArea {
                lines: lines
                    .iter()
                    .map(|(text, content)| (text.layout().clone(), content.clone()))
                    .collect(),
                advance: text_system
                    .advance(font_id, size, 'm')
                    .map_or(size, |advance| advance.width),
                line_height,
                hover,
                tracker,
                on_mouse,
            }
        });
        // Comes after the lines, so that they are laid out by then.
        let caret = self.caret.zip(self.cursor).and_then(|(caret, (row, col))| {
            let (text, content) = lines.get(row)?;
            let (index, _) = content.char_indices().nth(col)?;
            let layout = text.layout().clone();
            let place = move |_, _: &mut Window, _: &mut App| {
                if let Some(origin) = layout.position_for_index(index) {
                    caret.set(Bounds::new(origin, gpui::size(px(1.), line_height)));
                }
            };
            Some(canvas(place, |_, (), _, _| {}).absolute())
        });
        div()
            .relative()
            .flex()
            .flex_col()
            .when(measure.is_some(), |d| d.size_full().overflow_hidden())
            .font_family(family)
            .text_size(size)
            .line_height(line_height)
            .children(measure)
            .when_some(mouse, |d, mouse| mouse.listen(d))
            .children(
                lines
                    .into_iter()
                    .map(|(text, _)| div().h(line_height).whitespace_nowrap().child(text)),
            )
            .children(caret)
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

    fn texts(pieces: &[(Span, Mark)]) -> Vec<&str> {
        pieces.iter().map(|(s, _)| s.text.as_str()).collect()
    }

    /// The cursor cell becomes a piece of its own; returns the pieces and
    /// the cursor's index among them.
    fn isolate(line: &[Span], col: usize) -> (Vec<(Span, Mark)>, usize) {
        let pieces = mark(line, Some(col), 0..0);
        let index = pieces.iter().position(|(_, m)| *m == Mark::Cursor).unwrap();
        (pieces, index)
    }

    #[test]
    fn the_cursor_cell_becomes_a_span_of_its_own() {
        let bold = Span {
            bold: true,
            ..span("cd")
        };
        let (pieces, index) = isolate(&[span("ab"), bold.clone(), span("ef")], 3);

        assert_eq!(texts(&pieces), ["ab", "c", "d", "ef"]);
        assert_eq!(index, 2);
        assert!(pieces[1].0.bold && pieces[2].0.bold);
    }

    #[test]
    fn a_cursor_at_the_start_or_end_of_a_span_splits_once() {
        let (pieces, index) = isolate(&[span("ab"), span("cd")], 2);
        assert_eq!((texts(&pieces), index), (vec!["ab", "c", "d"], 1));

        let (pieces, index) = isolate(&[span("ab")], 1);
        assert_eq!((texts(&pieces), index), (vec!["a", "b"], 1));
    }

    #[test]
    fn a_cursor_past_the_end_pads_the_line() {
        let (pieces, index) = isolate(&[span("ab")], 4);
        assert_eq!((texts(&pieces), index), (vec!["ab", "  ", " "], 2));

        let (pieces, index) = isolate(&[span("ab")], 2);
        assert_eq!((texts(&pieces), index), (vec!["ab", " "], 1));

        let (pieces, index) = isolate(&[], 0);
        assert_eq!((texts(&pieces), index), (vec![" "], 0));
    }

    #[test]
    fn characters_count_as_one_column_each() {
        let (pieces, index) = isolate(&[span("日本語")], 1);
        assert_eq!((texts(&pieces), index), (vec!["日", "本", "語"], 1));
    }

    #[test]
    fn a_selection_splits_spans_and_gives_way_to_the_cursor() {
        let marks = |pieces: &[(Span, Mark)]| pieces.iter().map(|(_, m)| *m).collect::<Vec<_>>();

        let pieces = mark(&[span("abc"), span("def")], None, 1..4);
        assert_eq!(texts(&pieces), ["a", "bc", "d", "ef"]);
        assert_eq!(
            marks(&pieces),
            [Mark::Plain, Mark::Selected, Mark::Selected, Mark::Plain]
        );

        let pieces = mark(&[span("abcd")], Some(2), 0..usize::MAX);
        assert_eq!(texts(&pieces), ["ab", "c", "d"]);
        assert_eq!(
            marks(&pieces),
            [Mark::Selected, Mark::Cursor, Mark::Selected]
        );

        let pieces = mark(&[span("ab")], None, 0..0);
        assert_eq!(marks(&pieces), [Mark::Plain]);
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
        let cell = gpui::size(px(8.), px(18.));

        assert_eq!(cells_in(bounds(800., 540.), cell), (100, 30));
        assert_eq!(cells_in(bounds(807.9, 557.), cell), (100, 30));
        assert_eq!(cells_in(bounds(3., 0.), cell), (1, 1));
        assert_eq!(
            cells_in(bounds(800., 540.), gpui::size(px(0.), px(0.))),
            (800, 540)
        );
    }

    #[gpui::test]
    fn the_caret_is_where_the_cursor_is_drawn(cx: &mut gpui::TestAppContext) {
        let cx = cx.add_empty_window();
        let mut caret_at = |cursor: Option<(usize, usize)>| {
            let caret = Caret::default();
            let mut grid = TextGrid::new(vec![vec![span("ab")], vec![span("日本")]]).caret(&caret);
            if let Some((row, col)) = cursor {
                grid = grid.cursor(row, col);
            }
            let space = gpui::size(px(400.), px(300.));
            cx.draw(gpui::point(px(10.), px(20.)), space, |_, _| {
                div().child(grid)
            });
            caret.bounds()
        };
        // Rows are 18px high, and the test font advances 8.4px.
        let at = |x: f32, y: f32| {
            let origin = gpui::point(px(x), px(y));
            Some(Bounds::new(origin, gpui::size(px(1.), px(18.))))
        };

        assert_eq!(caret_at(Some((0, 0))), at(10., 20.));
        assert_eq!(caret_at(Some((1, 1))).map(|b| b.origin.y), Some(px(38.)));
        assert!(caret_at(Some((1, 1))).unwrap().left() > px(10.));
        // Past the end of the line, where the cursor pads it.
        let past_end = caret_at(Some((0, 4))).unwrap();
        assert!(
            (f32::from(past_end.left()) - 43.6).abs() < 0.1,
            "{past_end:?}"
        );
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

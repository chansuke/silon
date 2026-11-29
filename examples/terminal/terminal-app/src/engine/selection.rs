//! A selection that stays on its text. Its ends follow their cells when
//! the screen scrolls, history is dropped or lines rewrap.

use ghostty_vt::Error;
use ghostty_vt::fmt::Format;
use ghostty_vt::screen::{CellWide, Screen as ScreenKind, TrackedGridRef};
use ghostty_vt::selection::{FormatOptions, Selection as CellRange};
use ghostty_vt::terminal::{Point as GridPoint, PointCoordinate, PointSpace, Terminal};
use terminal_core::Point;

/// Row and cell column, history included. The column can be one past the
/// last cell.
type Place = (u32, u16);

/// Row and cell column on the visible screen.
type VisiblePlace = (u16, u16);

/// A place between two cells: the left side of `cell`, or its right side
/// after the last cell of a row.
struct Edge {
    cell: TrackedGridRef,
    after: bool,
}

impl Edge {
    /// The edge at `at` on the visible screen, or at its end below it.
    fn new(terminal: &Terminal, at: Point) -> Result<Self, Error> {
        let (cols, last_row) = (terminal.cols()?, terminal.rows()? - 1);
        let (y, x) = if at.row > last_row {
            (last_row, cols)
        } else {
            (at.row, cell_column(terminal, at, cols)?)
        };
        let after = x == cols;
        let cell = terminal.track_grid_ref(viewport(x - u16::from(after), y))?;
        Ok(Self { cell, after })
    }

    /// Where the edge is now, unless its cell is gone.
    fn place(&self) -> Result<Option<Place>, Error> {
        let cell = self.cell.point(PointSpace::Screen)?;
        Ok(cell.map(|cell| (cell.y, cell.x + u16::from(self.after))))
    }
}

fn viewport(x: u16, y: u16) -> GridPoint {
    GridPoint::Viewport(PointCoordinate { x, y: y.into() })
}

/// The cell column where character `at.col` of row `at.row`, or of the
/// last row, starts, or `cols` past the last one. A wide character takes two cells.
pub fn cell_column(terminal: &Terminal, at: Point, cols: u16) -> Result<u16, Error> {
    let row = at.row.min(terminal.rows()? - 1);
    let mut chars = 0;
    for x in 0..cols {
        let cell = terminal.grid_ref(viewport(x, row))?.cell()?;
        if matches!(cell.wide()?, CellWide::SpacerTail | CellWide::SpacerHead) {
            continue;
        }
        if chars == at.col {
            return Ok(x);
        }
        chars += 1;
    }
    Ok(cols)
}

pub struct Selection {
    /// The screen it was made on. It does not show on the other one.
    screen: ScreenKind,
    anchor: Edge,
    head: Edge,
}

impl Selection {
    pub fn start(terminal: &Terminal, at: Point) -> Result<Self, Error> {
        Ok(Self {
            screen: terminal.active_screen()?,
            anchor: Edge::new(terminal, at)?,
            head: Edge::new(terminal, at)?,
        })
    }

    pub fn extend(&mut self, terminal: &Terminal, at: Point) -> Result<(), Error> {
        if self.screen == terminal.active_screen()? {
            self.head = Edge::new(terminal, at)?;
        }
        Ok(())
    }

    /// The two ends in reading order, if there is anything between them.
    fn ends(&self, terminal: &Terminal) -> Result<Option<(Place, Place)>, Error> {
        if self.screen != terminal.active_screen()? {
            return Ok(None);
        }
        let ends = self.anchor.place()?.zip(self.head.place()?);
        Ok(ends
            .filter(|(anchor, head)| anchor != head)
            .map(|(anchor, head)| (anchor.min(head), anchor.max(head))))
    }

    /// The row and cell column of both ends on the visible screen, cut to
    /// what is visible.
    pub fn visible(
        &self,
        terminal: &Terminal,
    ) -> Result<Option<(VisiblePlace, VisiblePlace)>, Error> {
        let Some((from, to)) = self.ends(terminal)? else {
            return Ok(None);
        };
        let first = terminal.grid_ref(viewport(0, 0))?;
        let Some(first) = terminal.point_from_grid_ref(&first, PointSpace::Screen)? else {
            return Ok(None);
        };
        let (cols, rows) = (terminal.cols()?, terminal.rows()?);
        let top = (first.y, 0);
        let bottom = (first.y + u32::from(rows) - 1, cols);
        let (from, to) = (from.max(top), to.min(bottom));
        // Both differences are below `rows`, since the ends were cut.
        let row = |y: u32| (y - first.y) as u16;
        Ok((from < to).then(|| ((row(from.0), from.1), (row(to.0), to.1))))
    }

    /// The selected text, with wrapped lines joined and trailing blanks
    /// dropped.
    pub fn text(&self, terminal: &Terminal) -> Result<Option<String>, Error> {
        let Some((from, to)) = self.ends(terminal)? else {
            return Ok(None);
        };
        // libghostty includes both end cells, so count the cells from the
        // top and step back from the end.
        let cols = u64::from(terminal.cols()?);
        let index = |(y, x): Place| u64::from(y) * cols + u64::from(x);
        let (first, end) = (index(from), index(to));
        if first == end {
            return Ok(None);
        }
        let cell = |index: u64| {
            terminal.grid_ref(GridPoint::Screen(PointCoordinate {
                x: (index % cols) as u16,
                y: (index / cols) as u32,
            }))
        };
        let range = CellRange::new(cell(first)?, cell(end - 1)?, false);
        let options = FormatOptions::new()
            .with_emit_format(Format::Plain)
            .with_unwrap(true)
            .with_trim(true)
            .with_selection(&range);
        let text = terminal.format_selection_alloc(options)?;
        Ok(text
            .map(|text| String::from_utf8_lossy(&text).into_owned())
            .filter(|text| !text.is_empty()))
    }
}

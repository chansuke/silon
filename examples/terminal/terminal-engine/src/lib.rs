//! One session's VT emulator: libghostty-vt behind a sans-IO interface.
//! Bytes from the program go in, and screens, replies and reports come out.
//! It never touches the PTY, so tests feed it bytes. libghostty-vt handles
//! are `!Send`, so an engine lives on the thread that created it.

use ghostty_vt::key::{self, Action, Encoder, Mods};
use ghostty_vt::render::{CellIterator, RenderState, RowIterator};
use ghostty_vt::screen::{CellWide, Screen as ScreenKind};
use ghostty_vt::style::{RgbColor, Underline};
use ghostty_vt::terminal::{Event, Mode, Options, ScrollViewport, Terminal};
use terminal_core::{
    CellPixels, Key, Mouse, MouseButton, MouseKind, Point, Rgb, Screen, Size, Span,
};

use mouse::MouseReports;
use selection::Selection;

mod mouse;
mod selection;

pub use ghostty_vt::Error;

/// What the program asked for besides drawing.
#[derive(Debug, PartialEq, Eq)]
pub enum Report {
    /// Bytes for the program, such as the answer to a cursor query.
    Reply(Vec<u8>),
    Title(String),
    /// The working directory, as the shell reported it (OSC 7).
    Cwd(String),
    Bell,
}

pub struct Engine {
    terminal: Terminal,
    render: RenderState,
    rows: RowIterator,
    cells: CellIterator,
    keys: Encoder,
    event: key::Event,
    mouse: MouseReports,
    selection: Option<Selection>,
    /// The cell size the view last reported.
    cell: Option<CellPixels>,
}

fn content_color(color: RgbColor) -> Rgb {
    Rgb(color.r, color.g, color.b)
}

impl Engine {
    pub fn new(size: Size) -> Result<Self, Error> {
        let mut engine = Self {
            terminal: Terminal::new(Options {
                cols: size.cols.max(1),
                rows: size.rows.max(1),
                ..Options::default()
            })?,
            render: RenderState::new()?,
            rows: RowIterator::new()?,
            cells: CellIterator::new()?,
            keys: Encoder::new()?,
            event: key::Event::new()?,
            mouse: MouseReports::new()?,
            selection: None,
            cell: None,
        };
        engine.resize(size)?;
        Ok(engine)
    }

    /// Feeds the program's output and returns what it asked for.
    pub fn feed(&mut self, bytes: &[u8]) -> Vec<Report> {
        self.terminal.vt_write(bytes);
        self.terminal
            .events()
            .filter_map(|event| match event {
                Event::PtyWrite(bytes) => Some(Report::Reply(bytes)),
                Event::TitleChanged(title) => Some(Report::Title(title)),
                Event::PwdChanged(cwd) => Some(Report::Cwd(cwd)),
                Event::Bell => Some(Report::Bell),
                _ => None,
            })
            .collect()
    }

    pub fn resize(&mut self, size: Size) -> Result<(), Error> {
        self.cell = size.cell;
        // Without a cell size, size queries get zero pixels, which means
        // unknown, as in the window size.
        let (width, height) = size.cell.map_or((0, 0), |cell| (cell.width, cell.height));
        self.terminal.resize(
            size.cols.max(1),
            size.rows.max(1),
            width.into(),
            height.into(),
        )
    }

    /// Scrolls `lines`, up when negative. Full-screen programs (the
    /// alternate screen) get arrow keys instead, as with xterm's alternate
    /// scroll mode; returns the bytes to send them.
    pub fn scroll(&mut self, lines: i32) -> Result<Vec<u8>, Error> {
        if self.terminal.active_screen()? == ScreenKind::Alternate {
            let name = if lines.is_negative() { "up" } else { "down" };
            let arrow = Key {
                key: name.into(),
                ..Key::default()
            };
            let once = self.key(&arrow)?;
            return Ok(once.repeat(lines.unsigned_abs() as usize));
        }
        self.terminal
            .scroll_viewport(ScrollViewport::Delta(lines as isize));
        Ok(Vec::new())
    }

    /// Brings the view back to the latest output and drops the selection,
    /// as typing does.
    fn typed(&mut self) {
        self.terminal.scroll_viewport(ScrollViewport::Bottom);
        self.selection = None;
    }

    /// The bytes for `key`, in the encoding the program asked for.
    pub fn key(&mut self, key: &Key) -> Result<Vec<u8>, Error> {
        self.typed();
        let Some(code) = code(&key.key) else {
            // Keys libghostty does not name still type their text.
            return Ok(match (&key.text, key.ctrl || key.alt) {
                (Some(text), false) => text.as_bytes().to_vec(),
                _ => Vec::new(),
            });
        };
        let mut mods = Mods::empty();
        mods.set(Mods::CTRL, key.ctrl);
        mods.set(Mods::ALT, key.alt);
        mods.set(Mods::SHIFT, key.shift);
        let text = key
            .text
            .clone()
            .filter(|t| !t.chars().any(char::is_control));
        self.event
            .set_action(Action::Press)
            .set_key(code)
            .set_mods(mods)
            // Counts only when there is text and Shift is held.
            .set_consumed_mods(Mods::SHIFT)
            .set_utf8(text)
            // The event still holds the last key's, so always set it.
            .set_unshifted_codepoint(code_point(&key.key));
        self.keys.set_options_from_terminal(&self.terminal);
        let mut bytes = Vec::new();
        self.keys.encode_to_vec(&self.event, &mut bytes)?;
        Ok(bytes)
    }

    /// The bytes for typed `text`: the text itself.
    pub fn text(&mut self, text: &str) -> Vec<u8> {
        self.typed();
        text.as_bytes().to_vec()
    }

    /// The bytes for pasting `text`: bracketed when the program asked for
    /// it, with control bytes made harmless.
    pub fn paste(&mut self, text: &str) -> Result<Vec<u8>, Error> {
        self.typed();
        let bracketed = self.terminal.mode(Mode::BRACKETED_PASTE)?;
        let mut data = text.as_bytes().to_vec();
        let mut buf = vec![0; data.len() + 16];
        loop {
            match ghostty_vt::paste::encode(&mut data, bracketed, &mut buf) {
                Ok(written) => {
                    buf.truncate(written);
                    return Ok(buf);
                }
                Err(Error::OutOfSpace { required }) => buf.resize(required, 0),
                Err(err) => return Err(err),
            }
        }
    }

    /// Takes what the mouse did. A program that tracks the mouse gets the
    /// bytes returned; otherwise it selects text and scrolls.
    pub fn mouse(&mut self, mouse: &Mouse) -> Result<Vec<u8>, Error> {
        if let Some(bytes) = self.mouse.encode(&self.terminal, mouse, self.cell)? {
            if matches!(mouse.kind, MouseKind::Press(_)) {
                self.selection = None;
            }
            return Ok(bytes);
        }
        match mouse.kind {
            MouseKind::Press(MouseButton::Left) => self.select_from(mouse.edge)?,
            MouseKind::Move(Some(MouseButton::Left)) => self.select_to(mouse.edge)?,
            MouseKind::Wheel(lines) => return self.scroll(lines),
            _ => {}
        }
        Ok(Vec::new())
    }

    /// Starts a selection at `at` on the visible screen.
    fn select_from(&mut self, at: Point) -> Result<(), Error> {
        self.selection = Some(Selection::start(&self.terminal, at)?);
        Ok(())
    }

    /// Moves the end of the selection to `at` on the visible screen.
    fn select_to(&mut self, at: Point) -> Result<(), Error> {
        match &mut self.selection {
            Some(selection) => selection.extend(&self.terminal, at),
            None => Ok(()),
        }
    }

    /// The selected text, including what has scrolled out of view.
    pub fn selected_text(&self) -> Result<Option<String>, Error> {
        match &self.selection {
            Some(selection) => selection.text(&self.terminal),
            None => Ok(None),
        }
    }

    /// The visible screen, as styled spans.
    pub fn screen(&mut self) -> Result<Screen, Error> {
        let selected = match &self.selection {
            Some(selection) => selection.visible(&self.terminal)?,
            None => None,
        };
        let snapshot = self.render.update(&self.terminal)?;
        let colors = snapshot.colors()?;
        let cursor = snapshot.cursor()?;
        let cursor_at = cursor
            .viewport
            .filter(|_| cursor.visible)
            .map(|c| (c.y, c.x));
        let mut lines = Vec::new();
        let mut rows = self.rows.update(&snapshot)?;
        while let Some(row) = rows.next() {
            let mut cells = self.cells.update(row)?;
            let mut spans: Vec<Span> = Vec::new();
            // Where the line's styled or non-blank content ends.
            let mut content_end = (0usize, 0usize);
            while let Some(cell) = cells.next() {
                let wide = cell.raw_cell()?.wide()?;
                // A wide character before it takes the tail, and a head is
                // the last cell of a row, left blank.
                if matches!(wide, CellWide::SpacerTail | CellWide::SpacerHead) {
                    continue;
                }
                let style = cell.style()?;
                let (mut fg, mut bg) = (
                    cell.fg_color()?.map(content_color),
                    cell.bg_color()?.map(content_color),
                );
                if style.inverse {
                    let fg_or_default = fg.unwrap_or(content_color(colors.foreground));
                    fg = Some(bg.unwrap_or(content_color(colors.background)));
                    bg = Some(fg_or_default);
                }
                let graphemes = cell.graphemes()?;
                let blank = graphemes.is_empty() || graphemes == [' '];
                let cells = match wide {
                    CellWide::Wide => Some(2),
                    _ if graphemes.len() > 1 => Some(1),
                    _ => None,
                };
                let text: String = if graphemes.is_empty() {
                    " ".into()
                } else {
                    graphemes.into_iter().collect()
                };
                let span = Span {
                    text,
                    cells,
                    fg,
                    bg,
                    bold: style.bold,
                    italic: style.italic,
                    underline: style.underline != Underline::None,
                };
                let plain = blank && bg.is_none() && !span.underline;
                match spans.last_mut() {
                    Some(last)
                        if (last.cells, span.cells) == (None, None)
                            && (last.fg, last.bg, last.bold, last.italic, last.underline)
                                == (span.fg, span.bg, span.bold, span.italic, span.underline) =>
                    {
                        last.text.push_str(&span.text);
                    }
                    _ => spans.push(span),
                }
                if !plain {
                    let last = spans.len() - 1;
                    content_end = (spans.len(), spans[last].text.chars().count());
                }
            }
            // Drop the blank, unstyled cells after the last content.
            let (keep, chars_in_last) = content_end;
            spans.truncate(keep);
            if let Some(last) = spans.last_mut() {
                last.text = last.text.chars().take(chars_in_last).collect();
            }
            lines.push(spans);
        }
        let point = |(row, col)| Point { row, col };
        Ok(Screen {
            lines,
            cursor: cursor_at,
            selection: selected.map(|(from, to)| (point(from), point(to))),
            scrolled_back: !self.terminal.is_viewport_active()?,
            hover: self.terminal.mode(Mode::ANY_MOUSE)?,
        })
    }
}

/// The character a key named the way GPUI names it types without
/// modifiers, or NUL, which stands for none.
fn code_point(name: &str) -> char {
    let mut chars = name.chars();
    match (chars.next(), chars.next()) {
        (Some(c), None) => c,
        _ if name == "space" => ' ',
        _ => '\0',
    }
}

/// libghostty's code for a key named the way GPUI names it.
fn code(name: &str) -> Option<key::Key> {
    use key::Key as K;
    let letters = [
        K::A,
        K::B,
        K::C,
        K::D,
        K::E,
        K::F,
        K::G,
        K::H,
        K::I,
        K::J,
        K::K,
        K::L,
        K::M,
        K::N,
        K::O,
        K::P,
        K::Q,
        K::R,
        K::S,
        K::T,
        K::U,
        K::V,
        K::W,
        K::X,
        K::Y,
        K::Z,
    ];
    let digits = [
        K::Digit0,
        K::Digit1,
        K::Digit2,
        K::Digit3,
        K::Digit4,
        K::Digit5,
        K::Digit6,
        K::Digit7,
        K::Digit8,
        K::Digit9,
    ];
    let functions = [
        K::F1,
        K::F2,
        K::F3,
        K::F4,
        K::F5,
        K::F6,
        K::F7,
        K::F8,
        K::F9,
        K::F10,
        K::F11,
        K::F12,
    ];
    if let [c] = name.as_bytes() {
        let c = c.to_ascii_lowercase();
        return match c {
            b'a'..=b'z' => Some(letters[usize::from(c - b'a')]),
            b'0'..=b'9' => Some(digits[usize::from(c - b'0')]),
            b'`' => Some(K::Backquote),
            b'\\' => Some(K::Backslash),
            b'[' => Some(K::BracketLeft),
            b']' => Some(K::BracketRight),
            b',' => Some(K::Comma),
            b'=' => Some(K::Equal),
            b'-' => Some(K::Minus),
            b'.' => Some(K::Period),
            b'\'' => Some(K::Quote),
            b';' => Some(K::Semicolon),
            b'/' => Some(K::Slash),
            b' ' => Some(K::Space),
            _ => None,
        };
    }
    if let Some(n) = name.strip_prefix('f').and_then(|n| n.parse::<usize>().ok()) {
        return n.checked_sub(1).and_then(|i| functions.get(i).copied());
    }
    Some(match name {
        "enter" => K::Enter,
        "tab" => K::Tab,
        "backspace" => K::Backspace,
        "escape" => K::Escape,
        "space" => K::Space,
        "up" => K::ArrowUp,
        "down" => K::ArrowDown,
        "left" => K::ArrowLeft,
        "right" => K::ArrowRight,
        "home" => K::Home,
        "end" => K::End,
        "pageup" => K::PageUp,
        "pagedown" => K::PageDown,
        "insert" => K::Insert,
        "delete" => K::Delete,
        _ => return None,
    })
}

#[cfg(test)]
mod tests;

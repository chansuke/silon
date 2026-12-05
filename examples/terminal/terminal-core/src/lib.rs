//! Pure terminal workspace: sessions, the active one, and what each shows.
//! No GPUI, no PTY, no VT parser. The app runs each session's shell and
//! VT emulator as a subscription and reports screens back as actions.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use silon_core::{Command, Feature};

/// A color the running program chose.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Rgb(pub u8, pub u8, pub u8);

/// A run of cells with one style. Colors left out are the defaults.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Span {
    pub text: String,
    /// How many cells the whole text takes, when it is a single unit such
    /// as a wide character or a letter with combining marks. Otherwise
    /// each character takes one cell.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cells: Option<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fg: Option<Rgb>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bg: Option<Rgb>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub bold: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub italic: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub underline: bool,
}

/// What a session shows. Columns count cells, so a wide character takes
/// two.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Screen {
    pub lines: Vec<Vec<Span>>,
    /// Row and column of the cursor, when it is shown.
    pub cursor: Option<(u16, u16)>,
    /// The ends of the visible part of the selection, in reading order.
    /// The session keeps the selection itself, which stays on its text
    /// when the screen scrolls.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub selection: Option<(Point, Point)>,
    /// Whether the view shows history instead of the latest output.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub scrolled_back: bool,
    /// Whether the program asked for mouse moves without a button.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub hover: bool,
}

impl Screen {
    /// The text of each line, without styles.
    pub fn text(&self) -> Vec<String> {
        self.lines
            .iter()
            .map(|spans| spans.iter().map(|s| s.text.as_str()).collect())
            .collect()
    }
}

/// A cell of the screen, or the place on its left, depending on the use.
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, JsonSchema,
)]
pub struct Point {
    pub row: u16,
    pub col: u16,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub enum MouseButton {
    Left,
    Middle,
    Right,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub enum MouseKind {
    Press(MouseButton),
    Release(MouseButton),
    /// Moved, with this button held.
    Move(Option<MouseButton>),
    /// Lines the wheel scrolled, up when negative.
    Wheel(i32),
}

/// One thing the mouse did, as plain data. The session sends it to a
/// program that tracks the mouse, or else selects text and scrolls. With
/// Shift held it never goes to the program.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Mouse {
    pub kind: MouseKind,
    /// The cell under the pointer.
    pub cell: Point,
    /// The nearest place between two cells, where a selection would end.
    pub edge: Point,
    /// The pointer in pixels, for programs that ask for pixels. It is used
    /// only when it is inside `cell`.
    #[serde(default)]
    pub pixel: Pixel,
    #[serde(default)]
    pub shift: bool,
    #[serde(default)]
    pub alt: bool,
    #[serde(default)]
    pub ctrl: bool,
}

/// Columns and rows of the terminal grid, and the size of a cell when it
/// is known. Programs that work in pixels need the cell size.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Size {
    pub cols: u16,
    pub rows: u16,
    #[serde(default)]
    pub cell: Option<CellPixels>,
}

impl Default for Size {
    fn default() -> Self {
        Self {
            cols: 100,
            rows: 30,
            cell: None,
        }
    }
}

/// The width and height of one cell in whole pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct CellPixels {
    pub width: u16,
    pub height: u16,
}

/// A place on the grid in pixels, from its top left. Its cell is the
/// pixel divided by [`CellPixels`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Pixel {
    pub x: u32,
    pub y: u32,
}

/// One key press, as plain data. The session encodes it for the program,
/// which depends on the modes the program set.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Key {
    /// The key's name: `a`, `enter`, `up`, `f1`, ...
    pub key: String,
    /// The text the press types, with Shift and the layout applied.
    #[serde(default)]
    pub text: Option<String>,
    #[serde(default)]
    pub ctrl: bool,
    #[serde(default)]
    pub alt: bool,
    #[serde(default)]
    pub shift: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Session {
    pub id: u32,
    /// What the program called the session (OSC 0/2), or its shell.
    pub title: String,
    /// The working directory the shell reported (OSC 7), if any.
    pub cwd: Option<String>,
    pub screen: Screen,
    /// Bells rung since the session was last active.
    pub bells: u32,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TermState {
    /// The program each new session runs.
    pub shell: Vec<String>,
    pub size: Size,
    pub sessions: Vec<Session>,
    pub active: Option<u32>,
    pub next_id: u32,
}

impl TermState {
    pub fn new(shell: Vec<String>) -> Self {
        Self {
            shell,
            size: Size::default(),
            sessions: Vec::new(),
            active: None,
            next_id: 0,
        }
    }

    pub fn session(&self, id: u32) -> Option<&Session> {
        self.sessions.iter().find(|s| s.id == id)
    }

    fn session_mut(&mut self, id: u32) -> Option<&mut Session> {
        self.sessions.iter_mut().find(|s| s.id == id)
    }

    pub fn active_session(&self) -> Option<&Session> {
        self.active.and_then(|id| self.session(id))
    }

    fn pty(&self, id: u32) -> Pty {
        Pty {
            id,
            shell: self.shell.clone(),
        }
    }

    fn type_into(&self, id: u32, input: Input) -> TermCommand {
        Command::perform(TermEffect::Input {
            to: self.pty(id),
            input,
        })
    }

    fn type_into_active(&self, input: Input) -> TermCommand {
        match self.active {
            Some(id) => self.type_into(id, input),
            None => Command::none(),
        }
    }

    fn activate(&mut self, id: u32) {
        if let Some(session) = self.session_mut(id) {
            session.bells = 0;
            self.active = Some(id);
        }
    }

    /// Removes session `id`, moving to its neighbour if it was active.
    fn remove(&mut self, id: u32) {
        let Some(index) = self.sessions.iter().position(|s| s.id == id) else {
            return;
        };
        self.sessions.remove(index);
        if self.active == Some(id) {
            self.active = None;
            let neighbour = index.min(self.sessions.len().saturating_sub(1));
            if let Some(next) = self.sessions.get(neighbour).map(|s| s.id) {
                self.activate(next);
            }
        }
    }
}

type TermCommand = Command<TermEffect>;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub enum TermAction {
    /// Opens a session running the shell and makes it active.
    NewSession,
    /// Ends session `id` and its program.
    Close(u32),
    Activate(u32),
    /// The window fits `size` now; every session follows.
    Resized(Size),
    /// A key pressed in the active session.
    Key(Key),
    /// Text typed into the active session, as an input method committed it.
    Text(String),
    /// Text pasted into the active session.
    Paste(String),
    /// What the mouse did over the active session.
    Mouse(Mouse),
    /// Copies the active session's selection to the clipboard.
    Copy,
    /// A session was asked to copy, and this text was selected.
    Copied(String),
    /// Session `id` shows `screen`.
    Painted {
        id: u32,
        screen: Screen,
    },
    Titled {
        id: u32,
        title: String,
    },
    MovedTo {
        id: u32,
        cwd: String,
    },
    Rang {
        id: u32,
    },
    /// The program of session `id` ended.
    Exited {
        id: u32,
        code: Option<i32>,
    },
}

/// What the app sends into a running session.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub enum Input {
    Key(Key),
    /// Typed text, sent as it is.
    Text(String),
    Paste(String),
    Resize(Size),
    /// Lines to scroll, up when negative: through history, or as arrow
    /// keys when a full-screen program is running.
    Scroll(i32),
    Mouse(Mouse),
    /// Asks for the selected text, which comes back as `Copied`.
    Copy,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub enum TermEffect {
    Input {
        to: Pty,
        input: Input,
    },
    /// Puts this text on the clipboard.
    Copy(String),
}

/// The program of one session, in its PTY, behind its VT emulator.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize)]
pub struct Pty {
    pub id: u32,
    pub shell: Vec<String>,
}

pub struct Terminal;

impl Feature for Terminal {
    type State = TermState;
    type Action = TermAction;
    type Effect = TermEffect;
    type Subscription = Pty;

    fn update(state: &mut TermState, action: TermAction) -> TermCommand {
        match action {
            TermAction::NewSession => {
                let Some(next_id) = state.next_id.checked_add(1) else {
                    return Command::none();
                };
                let id = state.next_id;
                state.next_id = next_id;
                state.sessions.push(Session {
                    id,
                    title: state.shell.first().cloned().unwrap_or_default(),
                    cwd: None,
                    screen: Screen::default(),
                    bells: 0,
                });
                state.activate(id);
                // The store opens the session's stream before it runs this,
                // so the size reaches the new session.
                return state.type_into(id, Input::Resize(state.size));
            }
            TermAction::Close(id) => state.remove(id),
            TermAction::Activate(id) => state.activate(id),
            TermAction::Resized(size) => {
                if size != state.size && size.cols > 0 && size.rows > 0 {
                    state.size = size;
                    let ids: Vec<u32> = state.sessions.iter().map(|s| s.id).collect();
                    return Command::batch(
                        ids.into_iter()
                            .map(|id| state.type_into(id, Input::Resize(size))),
                    );
                }
            }
            TermAction::Key(key) => {
                // Shift with Page Up or Down pages through history, as in
                // most terminals; the program does not see it.
                let page = i32::from(state.size.rows.saturating_sub(1).max(1));
                let paged = match (key.shift, key.key.as_str()) {
                    (true, "pageup") => Some(-page),
                    (true, "pagedown") => Some(page),
                    _ => None,
                };
                return match paged {
                    Some(lines) => state.type_into_active(Input::Scroll(lines)),
                    None => state.type_into_active(Input::Key(key)),
                };
            }
            TermAction::Text(text) => {
                if !text.is_empty() {
                    return state.type_into_active(Input::Text(text));
                }
            }
            TermAction::Paste(text) => {
                if !text.is_empty() {
                    return state.type_into_active(Input::Paste(text));
                }
            }
            TermAction::Mouse(mouse) => return state.type_into_active(Input::Mouse(mouse)),
            TermAction::Copy => return state.type_into_active(Input::Copy),
            TermAction::Copied(text) => return Command::perform(TermEffect::Copy(text)),
            TermAction::Painted { id, screen } => {
                if let Some(session) = state.session_mut(id) {
                    session.screen = screen;
                }
            }
            TermAction::Titled { id, title } => {
                if let Some(session) = state.session_mut(id) {
                    session.title = title;
                }
            }
            TermAction::MovedTo { id, cwd } => {
                if let Some(session) = state.session_mut(id) {
                    session.cwd = Some(cwd);
                }
            }
            TermAction::Rang { id } => {
                let active = state.active;
                if let Some(session) = state.session_mut(id)
                    && active != Some(id)
                {
                    session.bells += 1;
                }
            }
            TermAction::Exited { id, .. } => state.remove(id),
        }
        Command::none()
    }

    fn subscriptions(state: &TermState) -> Vec<Pty> {
        state.sessions.iter().map(|s| state.pty(s.id)).collect()
    }

    fn coalesce_key(action: &TermAction) -> Option<String> {
        match action {
            // Each screen replaces the whole one before it.
            TermAction::Painted { id, .. } => Some(format!("painted {id}")),
            // The mouse changes nothing here, only in the session.
            TermAction::Mouse(Mouse {
                kind: MouseKind::Move(_),
                ..
            }) => Some("mouse move".into()),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests;

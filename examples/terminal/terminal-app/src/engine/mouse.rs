//! Encodes the mouse for programs that track it.

use ghostty_vt::Error;
use ghostty_vt::key::Mods;
use ghostty_vt::mouse::{Action, Button, Encoder, EncoderSize, Event, Position};
use ghostty_vt::terminal::Terminal;
use terminal_core::{Mouse, MouseButton, MouseKind};

use super::selection::cell_column;

pub struct MouseReports {
    encoder: Encoder,
    event: Event,
    /// Buttons whose press went to the program. Their moves and releases
    /// follow, whatever has changed since.
    held: Vec<MouseButton>,
}

fn button_of(button: MouseButton) -> Button {
    match button {
        MouseButton::Left => Button::Left,
        MouseButton::Middle => Button::Middle,
        MouseButton::Right => Button::Right,
    }
}

impl MouseReports {
    pub fn new() -> Result<Self, Error> {
        Ok(Self {
            encoder: Encoder::new()?,
            event: Event::new()?,
            held: Vec::new(),
        })
    }

    /// The bytes that report `mouse` to the program, which can be none, or
    /// `None` when the mouse is not the program's.
    pub fn encode(&mut self, terminal: &Terminal, mouse: &Mouse) -> Result<Option<Vec<u8>>, Error> {
        let for_program = match mouse.kind {
            MouseKind::Release(button) | MouseKind::Move(Some(button)) => {
                self.held.contains(&button)
            }
            MouseKind::Press(_) | MouseKind::Move(None) | MouseKind::Wheel(_) => {
                !mouse.shift && terminal.is_mouse_tracking()?
            }
        };
        if !for_program {
            return Ok(None);
        }
        let (action, button, times) = match mouse.kind {
            MouseKind::Press(button) => {
                self.held.retain(|held| *held != button);
                self.held.push(button);
                (Action::Press, Some(button_of(button)), 1)
            }
            MouseKind::Release(button) => {
                self.held.retain(|held| *held != button);
                (Action::Release, Some(button_of(button)), 1)
            }
            MouseKind::Move(button) => (Action::Motion, button.map(button_of), 1),
            // The wheel is two more buttons, pressed once per line.
            MouseKind::Wheel(lines) => {
                let button = if lines < 0 {
                    Button::Four
                } else {
                    Button::Five
                };
                (Action::Press, Some(button), lines.unsigned_abs())
            }
        };

        let (cols, rows) = (terminal.cols()?, terminal.rows()?);
        let y = mouse.cell.row.min(rows - 1);
        let x = cell_column(terminal, mouse.cell, cols)?.min(cols - 1);
        let mut mods = Mods::empty();
        mods.set(Mods::SHIFT, mouse.shift);
        mods.set(Mods::ALT, mouse.alt);
        mods.set(Mods::CTRL, mouse.ctrl);
        // The encoder works in pixels, so each cell is one pixel here.
        self.event
            .set_action(action)
            .set_button(button)
            .set_mods(mods)
            .set_position(Position {
                x: f32::from(x) + 0.5,
                y: f32::from(y) + 0.5,
            });
        self.encoder
            .set_options_from_terminal(terminal)
            .set_any_button_pressed(!self.held.is_empty())
            .set_size(EncoderSize {
                screen_width: cols.into(),
                screen_height: rows.into(),
                cell_width: 1,
                cell_height: 1,
                padding_top: 0,
                padding_bottom: 0,
                padding_right: 0,
                padding_left: 0,
            });
        let mut bytes = Vec::new();
        self.encoder.encode_to_vec(&self.event, &mut bytes)?;
        Ok(Some(bytes.repeat(times as usize)))
    }
}

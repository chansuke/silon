//! Encodes the mouse for programs that track it.

use ghostty_vt::Error;
use ghostty_vt::key::Mods;
use ghostty_vt::mouse::{Action, Button, Encoder, EncoderSize, Event, Position};
use ghostty_vt::terminal::Terminal;
use terminal_core::{CellPixels, Mouse, MouseButton, MouseKind};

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
    /// Without `cell`, each cell counts as one pixel.
    pub fn encode(
        &mut self,
        terminal: &Terminal,
        mouse: &Mouse,
        cell: Option<CellPixels>,
    ) -> Result<Option<Vec<u8>>, Error> {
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
                let button = if lines.is_negative() {
                    Button::Four
                } else {
                    Button::Five
                };
                (Action::Press, Some(button), lines.unsigned_abs())
            }
        };

        // The encoder drops most events outside the screen, but a drag can
        // go on there.
        let (cols, rows) = (terminal.cols()?, terminal.rows()?);
        let (width, height) = cell.map_or((1, 1), |cell| {
            (u32::from(cell.width.max(1)), u32::from(cell.height.max(1)))
        });
        let x = within(mouse.pixel.x, mouse.cell.col.min(cols - 1), width);
        let y = within(mouse.pixel.y, mouse.cell.row.min(rows - 1), height);
        let mut mods = Mods::empty();
        mods.set(Mods::SHIFT, mouse.shift);
        mods.set(Mods::ALT, mouse.alt);
        mods.set(Mods::CTRL, mouse.ctrl);
        self.event
            .set_action(action)
            .set_button(button)
            .set_mods(mods)
            .set_position(Position {
                x: x as f32 + 0.5,
                y: y as f32 + 0.5,
            });
        self.encoder
            .set_options_from_terminal(terminal)
            .set_size(EncoderSize {
                screen_width: u32::from(cols) * width,
                screen_height: u32::from(rows) * height,
                cell_width: width,
                cell_height: height,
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

/// `pixel` if it is in cell `at` of cells `size` pixels long, or else the
/// middle of that cell. The cell decides, so an event that gives only its
/// cell still reports that cell.
fn within(pixel: u32, at: u16, size: u32) -> u32 {
    let start = u32::from(at) * size;
    if (start..start + size).contains(&pixel) {
        pixel
    } else {
        start + size / 2
    }
}

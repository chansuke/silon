//! What the mouse does over a [`TextGrid`](super::TextGrid).

use std::cell::Cell;
use std::rc::Rc;

use gpui::{
    App, Entity, InteractiveElement, Modifiers, MouseButton, MouseDownEvent, MouseMoveEvent,
    MouseUpEvent, Pixels, Point, ScrollDelta, ScrollWheelEvent, Size,
};
use silon_gpui::Dispatcher;

use super::GridPoint;

/// A mouse button a grid reports.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GridButton {
    Left,
    Middle,
    Right,
}

impl GridButton {
    const ALL: [Self; 3] = [Self::Left, Self::Middle, Self::Right];
}

impl From<GridButton> for MouseButton {
    fn from(button: GridButton) -> Self {
        match button {
            GridButton::Left => Self::Left,
            GridButton::Middle => Self::Middle,
            GridButton::Right => Self::Right,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GridMouseKind {
    Press(GridButton),
    /// Released, here or outside the grid, after a press on the grid.
    Release(GridButton),
    /// Moved to another place, with the button that was pressed on the grid.
    Move(Option<GridButton>),
    /// Whole lines scrolled, up when negative.
    Wheel(i32),
}

/// One thing the mouse did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GridMouse {
    pub kind: GridMouseKind,
    /// The cell under the pointer.
    pub cell: GridPoint,
    /// The nearest place between two cells of the row.
    pub edge: GridPoint,
    pub shift: bool,
    pub alt: bool,
    pub ctrl: bool,
}

/// What the grid remembers between events.
#[derive(Default)]
pub(super) struct Tracker {
    /// The fraction of a line the wheel has scrolled.
    carry: f32,
    /// Buttons pressed on the grid and not released yet.
    held: Vec<GridButton>,
    /// Where the pointer was last reported.
    last: Option<(GridPoint, GridPoint)>,
}

/// Where the cells are, and where to report what the mouse does over them.
pub(super) struct MouseArea {
    /// The top left of the grid, once it is laid out.
    pub origin: Rc<Cell<Point<Pixels>>>,
    pub cell: Size<Pixels>,
    pub rows: usize,
    /// Whether to report moves without a button.
    pub hover: bool,
    pub tracker: Entity<Tracker>,
    pub on_mouse: Dispatcher<GridMouse>,
}

impl MouseArea {
    /// The cell under `position` and the edge nearest to it, on the
    /// nearest row.
    fn locate(&self, position: Point<Pixels>) -> Option<(GridPoint, GridPoint)> {
        let last = self.rows.checked_sub(1)?;
        let from = position - self.origin.get();
        let cols = from.x / self.cell.width;
        // The casts saturate: left of and above the grid is 0.
        let row = ((from.y / self.cell.height) as usize).min(last);
        let on_row = |col: f32| GridPoint {
            row,
            col: col as usize,
        };
        Some((on_row(cols), on_row(cols.round())))
    }

    fn report(
        &self,
        kind: GridMouseKind,
        (cell, edge): (GridPoint, GridPoint),
        modifiers: Modifiers,
        cx: &mut App,
    ) {
        self.on_mouse.dispatch(
            GridMouse {
                kind,
                cell,
                edge,
                shift: modifiers.shift,
                alt: modifiers.alt,
                ctrl: modifiers.control,
            },
            cx,
        );
    }

    fn press(&self, button: GridButton, event: &MouseDownEvent, cx: &mut App) {
        let Some(at) = self.locate(event.position) else {
            return;
        };
        self.tracker.update(cx, |tracker, _| {
            tracker.held.retain(|held| *held != button);
            tracker.held.push(button);
            tracker.last = Some(at);
        });
        self.report(GridMouseKind::Press(button), at, event.modifiers, cx);
    }

    fn release(&self, button: GridButton, event: &MouseUpEvent, cx: &mut App) {
        let was_held = self.tracker.update(cx, |tracker, _| {
            let before = tracker.held.len();
            tracker.held.retain(|held| *held != button);
            tracker.held.len() < before
        });
        if was_held && let Some(at) = self.locate(event.position) {
            self.report(GridMouseKind::Release(button), at, event.modifiers, cx);
        }
    }

    fn moved(&self, event: &MouseMoveEvent, cx: &mut App) {
        let button = match event.pressed_button {
            Some(pressed) => {
                let held = &self.tracker.read(cx).held;
                let Some(button) = held.iter().find(|held| pressed == (**held).into()) else {
                    return;
                };
                Some(*button)
            }
            None if self.hover => None,
            None => return,
        };
        let Some(at) = self.locate(event.position) else {
            return;
        };
        let last = self
            .tracker
            .update(cx, |tracker, _| tracker.last.replace(at));
        if last != Some(at) {
            self.report(GridMouseKind::Move(button), at, event.modifiers, cx);
        }
    }

    fn wheel(&self, event: &ScrollWheelEvent, cx: &mut App) {
        let Some(at) = self.locate(event.position) else {
            return;
        };
        let lines = self.tracker.update(cx, |tracker, _| {
            let (lines, carry) = wheel_lines(event.delta, self.cell.height, tracker.carry);
            tracker.carry = carry;
            lines
        });
        if lines != 0 {
            self.report(GridMouseKind::Wheel(lines), at, event.modifiers, cx);
        }
    }

    /// Reports what the mouse does over `element`.
    pub fn listen<E: InteractiveElement>(self, element: E) -> E {
        let area = Rc::new(self);
        let (moved, wheel) = (area.clone(), area.clone());
        let element = element
            .on_mouse_move(move |event, _, cx| moved.moved(event, cx))
            .on_scroll_wheel(move |event, _, cx| wheel.wheel(event, cx));
        GridButton::ALL
            .into_iter()
            .fold(element, |element, button| {
                let (down, up, up_out) = (area.clone(), area.clone(), area.clone());
                element
                    .on_mouse_down(button.into(), move |event, _, cx| {
                        down.press(button, event, cx);
                    })
                    .on_mouse_up(button.into(), move |event, _, cx| {
                        up.release(button, event, cx);
                    })
                    .on_mouse_up_out(button.into(), move |event, _, cx| {
                        up_out.release(button, event, cx);
                    })
            })
    }
}

/// The whole lines a wheel event scrolls, up when negative, and the
/// fraction left to carry to the next one.
fn wheel_lines(delta: ScrollDelta, line_height: Pixels, carry: f32) -> (i32, f32) {
    // GPUI's deltas are positive when the content should move down, which
    // is scrolling up.
    let lines = match delta {
        ScrollDelta::Lines(lines) => -lines.y,
        ScrollDelta::Pixels(pixels) => -f32::from(pixels.y) / f32::from(line_height).max(1.),
    };
    let total = carry + lines;
    let whole = total.trunc();
    // Saturates; a wheel never scrolls that far.
    (whole as i32, total - whole)
}

#[cfg(test)]
mod tests {
    use gpui::{point, px};

    use super::*;

    #[test]
    fn wheel_lines_scroll_up_for_positive_deltas_and_carry_fractions() {
        let line = px(20.);
        let lines = |y: f32| ScrollDelta::Lines(point(0., y));
        let pixels = |y: f32| ScrollDelta::Pixels(point(px(0.), px(y)));

        assert_eq!(wheel_lines(lines(3.), line, 0.), (-3, 0.));
        assert_eq!(wheel_lines(lines(-1.), line, 0.), (1, 0.));
        assert_eq!(wheel_lines(pixels(-50.), line, 0.), (2, 0.5));
        assert_eq!(wheel_lines(pixels(-10.), line, 0.5), (1, 0.));
        assert_eq!(wheel_lines(pixels(5.), line, 0.), (0, -0.25));
    }
}

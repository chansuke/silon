use std::cell::Cell;
use std::rc::Rc;

use gpui::{Bounds, Pixels};

/// Where the text cursor was drawn, for input methods to open their
/// candidates there. A view makes one each time it renders and gives it to
/// both the element that draws the cursor ([`TextGrid::caret`]) and the one
/// that takes the text ([`KeyCapture::caret`]).
///
/// [`TextGrid::caret`]: crate::TextGrid::caret
/// [`KeyCapture::caret`]: crate::KeyCapture::caret
#[derive(Clone, Debug, Default)]
pub struct Caret(Rc<Cell<Option<Bounds<Pixels>>>>);

impl Caret {
    /// The cursor's place in the window, once it has been laid out.
    pub(crate) fn bounds(&self) -> Option<Bounds<Pixels>> {
        self.0.get()
    }

    pub(crate) fn set(&self, bounds: Bounds<Pixels>) {
        self.0.set(Some(bounds));
    }
}

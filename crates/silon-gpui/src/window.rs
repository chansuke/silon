use std::cell::Cell;
use std::fmt;
use std::rc::Rc;

use futures::channel::oneshot;
use gpui::{AnyWindowHandle, App, Window};
use silon_core::BoxFuture;

/// Holds a window's handle so an [`AppEffectRunner`](crate::AppEffectRunner)
/// created before [`App::open_window`] can still reach it.
///
/// Pass a clone to the runner, then call [`WindowSlot::set`] with the handle
/// `open_window` returns. Effects act on the window through
/// [`WindowSlot::defer`] or [`WindowSlot::request`], both of which defer
/// until the current update ends so they also work when triggered from an
/// event handler on that window.
#[derive(Clone, Default)]
pub struct WindowSlot(Rc<Cell<Option<AnyWindowHandle>>>);

impl fmt::Debug for WindowSlot {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("WindowSlot")
            .field(&self.0.get().map(|handle| handle.window_id()))
            .finish()
    }
}

impl WindowSlot {
    pub fn new() -> Self {
        Self::default()
    }

    /// Binds the slot to `window`, replacing any handle stored before.
    pub fn set(&self, window: impl Into<AnyWindowHandle>) {
        self.0.set(Some(window.into()));
    }

    /// Clears the stored handle.
    pub fn clear(&self) {
        self.0.set(None);
    }

    /// The stored handle, if one has been set.
    pub fn get(&self) -> Option<AnyWindowHandle> {
        self.0.get()
    }

    /// Runs `f` with the window once the current update ends. Does nothing if
    /// no window is set or if it has already closed.
    pub fn defer(&self, cx: &mut App, f: impl FnOnce(&mut Window, &mut App) + 'static) {
        let slot = self.clone();
        cx.defer(move |cx| {
            if let Some(handle) = slot.0.get() {
                let _ = handle.update(cx, |_, window, cx| f(window, cx));
            }
        });
    }

    /// Like [`defer`](Self::defer), returning a future for `f`'s result.
    /// Resolves to `None` if no window is set or if it has already closed.
    ///
    /// Useful for effects that wait on a window operation such as
    /// [`Window::prompt`].
    pub fn request<R: Send + 'static>(
        &self,
        cx: &mut App,
        f: impl FnOnce(&mut Window, &mut App) -> R + 'static,
    ) -> BoxFuture<'static, Option<R>> {
        let (tx, rx) = oneshot::channel();
        let slot = self.clone();
        cx.defer(move |cx| {
            let result = slot
                .0
                .get()
                .and_then(|handle| handle.update(cx, |_, window, cx| f(window, cx)).ok());
            let _ = tx.send(result);
        });
        Box::pin(async move { rx.await.ok().flatten() })
    }
}

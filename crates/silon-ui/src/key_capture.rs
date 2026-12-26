use std::ops::Range;

use gpui::{
    AnyElement, App, AvailableSpace, Bounds, Context, ElementId, ElementInputHandler,
    EntityInputHandler, FocusHandle, InteractiveElement, IntoElement, KeyDownEvent, MouseButton,
    ParentElement, Pixels, Point, RenderOnce, Size, Styled, UTF16Selection, Window, canvas, div,
    point, prelude::FluentBuilder, px,
};
use silon_gpui::Dispatcher;

use crate::{Caret, Space, Theme};

/// One key press, as plain data a view can turn into an action.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct KeyPress {
    /// The key's name: `a`, `enter`, `up`, `f1`, ...
    pub key: String,
    /// The text the press types, with Shift and the layout applied.
    pub text: Option<String>,
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    /// Cmd on macOS, the Windows or Super key elsewhere.
    pub platform: bool,
}

impl KeyPress {
    /// Whether the press only types its text: printable text with no
    /// modifier but Shift. Such presses go to text input, where an input
    /// method may compose them.
    pub fn is_text(&self) -> bool {
        let printable = self
            .text
            .as_deref()
            .is_some_and(|text| !text.is_empty() && !text.chars().any(char::is_control));
        printable && !self.ctrl && !self.alt && !self.platform
    }

    /// Whether exactly these of Ctrl and Shift are held, without Alt.
    fn with(&self, ctrl: bool, shift: bool) -> bool {
        self.ctrl == ctrl && self.shift == shift && !self.alt
    }

    /// The platform's paste shortcut: Cmd-V on macOS, Ctrl-Shift-V or
    /// Shift-Insert elsewhere.
    pub fn is_paste(&self) -> bool {
        let v = self.key.eq_ignore_ascii_case("v");
        if cfg!(target_os = "macos") {
            self.platform && v && !self.ctrl && !self.alt
        } else {
            (self.with(true, true) && v) || (self.with(false, true) && self.key == "insert")
        }
    }

    /// The platform's copy shortcut: Cmd-C on macOS, Ctrl-Shift-C or
    /// Ctrl-Insert elsewhere, where Ctrl-C belongs to the program.
    pub fn is_copy(&self) -> bool {
        let c = self.key.eq_ignore_ascii_case("c");
        if cfg!(target_os = "macos") {
            self.platform && c && !self.ctrl && !self.alt
        } else {
            (self.with(true, true) && c) || (self.with(true, false) && self.key == "insert")
        }
    }
}

impl From<&gpui::Keystroke> for KeyPress {
    fn from(keystroke: &gpui::Keystroke) -> Self {
        let modifiers = keystroke.modifiers;
        Self {
            key: keystroke.key.clone(),
            text: keystroke.key_char.clone(),
            ctrl: modifiers.control,
            alt: modifiers.alt,
            shift: modifiers.shift,
            platform: modifiers.platform,
        }
    }
}

/// An area that takes keyboard focus when clicked and reports each key
/// pressed while focused. The focus handle is the element's own ephemeral
/// state; the view only sees [`KeyPress`]es.
#[derive(IntoElement)]
pub struct KeyCapture {
    id: ElementId,
    on_key: Option<Dispatcher<KeyPress>>,
    on_text: Option<Dispatcher<String>>,
    on_paste: Option<Dispatcher<String>>,
    on_copy: Option<Dispatcher<()>>,
    caret: Option<Caret>,
    autofocus: bool,
    fill: bool,
    grow: bool,
    bare: bool,
    children: Vec<AnyElement>,
}

impl KeyCapture {
    pub fn new(id: impl Into<ElementId>) -> Self {
        Self {
            id: id.into(),
            on_key: None,
            on_text: None,
            on_paste: None,
            on_copy: None,
            caret: None,
            autofocus: false,
            fill: false,
            grow: false,
            bare: false,
            children: Vec::new(),
        }
    }

    /// Dispatches every key pressed while the area has focus, except text
    /// when [`Self::on_text`] is set.
    pub fn on_key(mut self, dispatcher: Dispatcher<KeyPress>) -> Self {
        self.on_key = Some(dispatcher);
        self
    }

    /// Takes typed text through the platform's text input, so input
    /// methods (Japanese, Chinese, dead keys) work: dispatches each piece
    /// of committed text, and shows the text being composed meanwhile.
    pub fn on_text(mut self, dispatcher: Dispatcher<String>) -> Self {
        self.on_text = Some(dispatcher);
        self
    }

    /// On the platform's paste shortcut, dispatches the clipboard's text
    /// instead of the key.
    pub fn on_paste(mut self, dispatcher: Dispatcher<String>) -> Self {
        self.on_paste = Some(dispatcher);
        self
    }

    /// On the platform's copy shortcut, dispatches instead of the key. What
    /// to copy is the view's to decide.
    pub fn on_copy(mut self, dispatcher: Dispatcher<()>) -> Self {
        self.on_copy = Some(dispatcher);
        self
    }

    /// Opens the input method's candidates at `caret`, which a child sets,
    /// instead of at the area's top left.
    pub fn caret(mut self, caret: &Caret) -> Self {
        self.caret = Some(caret.clone());
        self
    }

    /// Takes focus when it is drawn and nothing else in the window has it.
    pub fn autofocus(mut self) -> Self {
        self.autofocus = true;
        self
    }

    /// Takes the full size of its parent.
    pub fn fill(mut self) -> Self {
        self.fill = true;
        self
    }

    /// Takes the remaining space of its parent.
    pub fn grow(mut self) -> Self {
        self.grow = true;
        self
    }

    /// Leaves off the padding, background, border and rounding so children
    /// share the area's exact bounds.
    pub fn bare(mut self) -> Self {
        self.bare = true;
        self
    }
}

impl ParentElement for KeyCapture {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.children.extend(elements);
    }
}

/// Text an input method is composing, before it is committed.
#[derive(Debug, Default, PartialEq, Eq)]
struct Composition {
    marked: Option<String>,
}

impl Composition {
    fn utf16_len(&self) -> usize {
        self.marked
            .as_deref()
            .map_or(0, |m| m.encode_utf16().count())
    }

    /// The input method replaced the composed text with `text`, still
    /// composing.
    fn mark(&mut self, text: &str) {
        self.marked = (!text.is_empty()).then(|| text.to_owned());
    }

    /// The input method committed `text`; returns what to dispatch.
    fn commit(&mut self, text: &str) -> Option<String> {
        self.marked = None;
        (!text.is_empty()).then(|| text.to_owned())
    }
}

/// The element's own state across frames: its focus, and what is being
/// composed.
struct CaptureState {
    focus: FocusHandle,
    composition: Composition,
    on_text: Option<Dispatcher<String>>,
    caret: Option<Caret>,
    /// Where the platform was last told the caret is.
    told: Option<Bounds<Pixels>>,
}

impl CaptureState {
    /// Where candidates open: at the caret, or at the top left of `area`
    /// when no caret is drawn.
    fn caret_in(&self, area: Bounds<Pixels>) -> Bounds<Pixels> {
        self.caret
            .as_ref()
            .and_then(Caret::bounds)
            .unwrap_or_else(|| Bounds::new(area.origin, gpui::size(px(1.), px(24.))))
    }

    /// Whether the caret has moved since this was last asked.
    fn caret_moved(&mut self, area: Bounds<Pixels>) -> bool {
        let now = Some(self.caret_in(area));
        std::mem::replace(&mut self.told, now) != now
    }
}

impl EntityInputHandler for CaptureState {
    fn text_for_range(
        &mut self,
        range: Range<usize>,
        adjusted: &mut Option<Range<usize>>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<String> {
        let marked = self.composition.marked.as_deref().unwrap_or("");
        let utf16: Vec<u16> = marked.encode_utf16().collect();
        let end = range.end.min(utf16.len());
        let start = range.start.min(end);
        *adjusted = Some(start..end);
        Some(String::from_utf16_lossy(&utf16[start..end]))
    }

    fn selected_text_range(
        &mut self,
        _ignore_disabled_input: bool,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        let end = self.composition.utf16_len();
        Some(UTF16Selection {
            range: end..end,
            reversed: false,
        })
    }

    fn marked_text_range(
        &self,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Range<usize>> {
        self.composition
            .marked
            .as_ref()
            .map(|_| 0..self.composition.utf16_len())
    }

    fn unmark_text(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        self.composition.marked = None;
        cx.notify();
    }

    fn replace_text_in_range(
        &mut self,
        _range: Option<Range<usize>>,
        text: &str,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let (Some(text), Some(on_text)) = (self.composition.commit(text), &self.on_text) {
            on_text.dispatch(text, cx);
        }
        cx.notify();
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        _range: Option<Range<usize>>,
        text: &str,
        _selected: Option<Range<usize>>,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.composition.mark(text);
        cx.notify();
    }

    fn bounds_for_range(
        &mut self,
        _range: Range<usize>,
        element_bounds: Bounds<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        Some(self.caret_in(element_bounds))
    }

    fn character_index_for_point(
        &mut self,
        _point: Point<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<usize> {
        None
    }
}

/// Where in `area` text of this `size` starts: at `caret`, moved as far as
/// needed to fit, or at the bottom left without one. Text that does not fit
/// starts at the edge.
fn composing_origin(
    caret: Option<Bounds<Pixels>>,
    size: Size<Pixels>,
    area: Bounds<Pixels>,
) -> Point<Pixels> {
    let wanted = caret.map_or(area.bottom_left(), |caret| caret.origin);
    point(
        wanted.x.min(area.right() - size.width).max(area.left()),
        wanted.y.min(area.bottom() - size.height).max(area.top()),
    )
}

/// Shows the text being composed over the area, at the caret. Must come
/// after the child that sets the caret, which it does during prepaint.
fn composing(marked: String, caret: Option<Caret>, theme: &Theme) -> impl IntoElement + use<> {
    let mut text = div()
        .rounded(theme.radius_sm)
        .bg(theme.colors.surface)
        .text_color(theme.colors.text)
        .whitespace_nowrap()
        .underline()
        .debug_selector(|| "composing".into())
        .child(marked)
        .into_any_element();
    canvas(
        move |area, window, cx| {
            let size = text.layout_as_root(AvailableSpace::min_size(), window, cx);
            let caret = caret.as_ref().and_then(Caret::bounds);
            text.prepaint_at(composing_origin(caret, size, area), window, cx);
            text
        },
        |_, mut text, window, cx| text.paint(window, cx),
    )
    .absolute()
    .top_0()
    .left_0()
    .size_full()
}

impl RenderOnce for KeyCapture {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let state = window.use_keyed_state(self.id.clone(), cx, |_, cx| CaptureState {
            focus: cx.focus_handle(),
            composition: Composition::default(),
            on_text: None,
            caret: None,
            told: None,
        });
        let takes_text = self.on_text.is_some();
        let on_text = self.on_text;
        let caret = self.caret;
        let drawn_caret = caret.clone();
        state.update(cx, |state, _| {
            state.on_text = on_text;
            state.caret = caret;
        });
        let (focus, marked) = {
            let state = state.read(cx);
            (state.focus.clone(), state.composition.marked.clone())
        };
        if self.autofocus && window.focused(cx).is_none() {
            let focus = focus.clone();
            window.defer(cx, move |window, cx| window.focus(&focus, cx));
        }
        let theme = Theme::of(cx);
        let border = if focus.is_focused(window) {
            theme.colors.accent
        } else {
            theme.colors.border
        };
        let on_key = self.on_key;
        let on_paste = self.on_paste;
        let on_copy = self.on_copy;
        let clicked: FocusHandle = focus.clone();
        let input_focus = focus.clone();
        // Registers the text input while painting, as GPUI requires.
        let text_input = takes_text.then(|| {
            canvas(
                |_, _, _| {},
                move |bounds, (), window, cx| {
                    // The platform asks for the caret only when told that
                    // it moved.
                    if input_focus.is_focused(window)
                        && state.update(cx, |state, _| state.caret_moved(bounds))
                    {
                        window.invalidate_character_coordinates();
                    }
                    window.handle_input(&input_focus, ElementInputHandler::new(bounds, state), cx);
                },
            )
            .absolute()
            .size_full()
        });
        let composing = marked.map(|marked| composing(marked, drawn_caret, theme));

        div()
            .id(self.id)
            .relative()
            .track_focus(&focus)
            .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                window.focus(&clicked, cx);
            })
            .on_key_down(move |event: &KeyDownEvent, _, cx| {
                let press = KeyPress::from(&event.keystroke);
                if press.key.is_empty() && press.text.is_none() {
                    // Names nothing and types nothing.
                    return;
                }
                if let (Some(on_paste), true) = (&on_paste, press.is_paste()) {
                    let text = cx.read_from_clipboard().and_then(|item| item.text());
                    if let Some(text) = text {
                        on_paste.dispatch(text, cx);
                    }
                    cx.stop_propagation();
                } else if let (Some(on_copy), true) = (&on_copy, press.is_copy()) {
                    on_copy.dispatch((), cx);
                    cx.stop_propagation();
                } else if takes_text && press.is_text() {
                    // Left to propagate: the platform hands it to the text
                    // input, through the input method if one is active.
                } else if let Some(on_key) = &on_key {
                    on_key.dispatch(press, cx);
                    cx.stop_propagation();
                }
            })
            .when(self.fill, |d| d.size_full())
            .when(self.grow, |d| d.flex_1().min_w_0().min_h_0())
            .when(!self.bare, |d| {
                d.p(theme.space(Space::Md))
                    .bg(theme.colors.background)
                    .border_1()
                    .border_color(border)
                    .rounded(theme.radius_md)
            })
            .children(text_input)
            .children(self.children)
            .children(composing)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[gpui::test]
    fn candidates_open_at_the_caret_or_else_at_the_top_left(cx: &mut gpui::TestAppContext) {
        let bounds = |x: f32, y: f32, w: f32, h: f32| {
            Bounds::new(gpui::point(px(x), px(y)), gpui::size(px(w), px(h)))
        };
        let area = bounds(5., 6., 400., 300.);
        let caret = Caret::default();
        let mut state = cx.update(|cx| CaptureState {
            focus: cx.focus_handle(),
            composition: Composition::default(),
            on_text: None,
            caret: Some(caret.clone()),
            told: None,
        });

        assert_eq!(state.caret_in(area), bounds(5., 6., 1., 24.));
        assert!(state.caret_moved(area));
        assert!(!state.caret_moved(area));

        caret.set(bounds(50., 60., 1., 18.));
        assert_eq!(state.caret_in(area), bounds(50., 60., 1., 18.));
        assert!(state.caret_moved(area));
        assert!(!state.caret_moved(area));

        state.caret = None;
        assert_eq!(state.caret_in(area), bounds(5., 6., 1., 24.));
    }

    #[test]
    fn composed_text_stays_inside_the_area() {
        let bounds = |x: f32, y: f32, w: f32, h: f32| {
            Bounds::new(point(px(x), px(y)), gpui::size(px(w), px(h)))
        };
        let area = bounds(10., 20., 400., 300.);
        let origin = |caret: Option<(f32, f32)>, w: f32, h: f32| {
            let caret = caret.map(|(x, y)| bounds(x, y, 1., 18.));
            let at = composing_origin(caret, gpui::size(px(w), px(h)), area);
            (f32::from(at.x), f32::from(at.y))
        };
        assert_eq!(origin(Some((50., 60.)), 40., 20.), (50., 60.));
        assert_eq!(origin(Some((400., 60.)), 40., 20.), (370., 60.));
        assert_eq!(origin(Some((50., 310.)), 40., 20.), (50., 300.));
        assert_eq!(origin(Some((50., 60.)), 500., 400.), (10., 20.));
        assert_eq!(origin(None, 40., 20.), (10., 300.));
    }

    #[gpui::test]
    fn composed_text_is_drawn_at_the_caret(cx: &mut gpui::TestAppContext) {
        cx.update(crate::init);
        let cx = cx.add_empty_window();
        let mut drawn = |cursor: (usize, usize)| {
            let space = gpui::size(px(400.), px(300.));
            cx.draw(gpui::point(px(10.), px(20.)), space, |_, cx| {
                let caret = Caret::default();
                let span = crate::Span {
                    text: " ".repeat(40),
                    ..Default::default()
                };
                let grid = crate::TextGrid::new(vec![vec![span]; 10])
                    .cursor(cursor.0, cursor.1)
                    .caret(&caret);
                div().relative().size_full().child(grid).child(composing(
                    "にほん".into(),
                    Some(caret),
                    Theme::of(cx),
                ))
            });
            cx.debug_bounds("composing").unwrap()
        };
        // Cells are 8.4px by 18px with the test font.
        let at = drawn((2, 5));
        assert!((f32::from(at.left()) - 52.).abs() < 0.1, "{at:?}");
        assert_eq!(at.top(), px(56.));
        // At the right edge it moves to the left to fit.
        let at = drawn((2, 47));
        assert!(at.right() <= px(410.) && at.left() > px(300.), "{at:?}");
        assert_eq!(at.top(), px(56.));
    }

    #[test]
    fn composing_then_committing_dispatches_only_the_commit() {
        let mut composition = Composition::default();
        composition.mark("に");
        composition.mark("にほ");
        assert_eq!(composition.marked.as_deref(), Some("にほ"));
        assert_eq!(composition.utf16_len(), 2);

        assert_eq!(composition.commit("日本"), Some("日本".into()));
        assert_eq!(composition, Composition::default());
    }

    #[test]
    fn an_empty_mark_or_commit_ends_the_composition_quietly() {
        let mut composition = Composition::default();
        composition.mark("a");
        composition.mark("");
        assert_eq!(composition.marked, None);

        composition.mark("a");
        assert_eq!(composition.commit(""), None);
        assert_eq!(composition.marked, None);
    }

    #[test]
    fn only_unmodified_printable_presses_are_text() {
        let press = |key: &str, text: Option<&str>| KeyPress {
            key: key.into(),
            text: text.map(Into::into),
            ..KeyPress::default()
        };
        assert!(press("a", Some("a")).is_text());
        assert!(press("space", Some(" ")).is_text());
        let shifted = KeyPress {
            shift: true,
            ..press("a", Some("A"))
        };
        assert!(shifted.is_text());

        assert!(!press("enter", Some("\n")).is_text());
        assert!(!press("tab", Some("\t")).is_text());
        assert!(!press("backspace", None).is_text());
        assert!(!press("a", Some("")).is_text());
        for modified in [
            KeyPress {
                ctrl: true,
                ..press("c", Some("c"))
            },
            KeyPress {
                alt: true,
                ..press("b", Some("b"))
            },
            KeyPress {
                platform: true,
                ..press("v", Some("v"))
            },
        ] {
            assert!(!modified.is_text(), "{modified:?}");
        }
    }
}

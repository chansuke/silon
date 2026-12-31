use gpui::{
    AnyElement, App, ElementId, InteractiveElement, IntoElement, ParentElement, RenderOnce,
    ScrollStrategy, StatefulInteractiveElement, Styled, UniformListScrollHandle, Window, div,
    prelude::FluentBuilder, uniform_list,
};
use silon_gpui::Dispatcher;

use crate::{Space, Theme};

type RenderRow = Box<dyn Fn(usize) -> AnyElement>;

/// A scrolling list of rows of one height that fills its space. It renders
/// only the rows in view, so it can be long.
#[derive(IntoElement)]
pub struct List {
    id: ElementId,
    count: usize,
    row: RenderRow,
    selected: Option<usize>,
    on_select: Option<Dispatcher<usize>>,
}

impl List {
    /// `row` renders the row at an index below `count`. `id` keys how far
    /// the list is scrolled.
    pub fn new<E: IntoElement>(
        id: impl Into<ElementId>,
        count: usize,
        row: impl Fn(usize) -> E + 'static,
    ) -> Self {
        Self {
            id: id.into(),
            count,
            row: Box::new(move |index| row(index).into_any_element()),
            selected: None,
            on_select: None,
        }
    }

    /// Marks a row, and scrolls to it whenever that becomes another one.
    pub fn selected(mut self, selected: Option<usize>) -> Self {
        self.selected = selected;
        self
    }

    /// Dispatches the index of a row that is clicked.
    pub fn on_select(mut self, on_select: Dispatcher<usize>) -> Self {
        self.on_select = Some(on_select);
        self
    }
}

#[derive(Default)]
struct Scroll {
    handle: UniformListScrollHandle,
    /// The selected row when the list was last drawn.
    selected: Option<usize>,
}

impl RenderOnce for List {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let scroll = window.use_keyed_state(self.id.clone(), cx, |_, _| Scroll::default());
        let handle = scroll.update(cx, |scroll, _| {
            if let Some(index) = self.selected
                && scroll.selected != self.selected
            {
                scroll.handle.scroll_to_item(index, ScrollStrategy::Center);
            }
            scroll.selected = self.selected;
            scroll.handle.clone()
        });
        let Self {
            count,
            row,
            selected,
            on_select,
            ..
        } = self;
        let rows = uniform_list("rows", count, move |range, _, cx| {
            let theme = Theme::of(cx);
            let padding = theme.space(Space::Sm);
            let radius = theme.radius_sm;
            let (marked, hovered) = (theme.colors.selection, theme.colors.neutral);
            range
                .map(|index| {
                    div()
                        .id(index)
                        .w_full()
                        .px(padding)
                        .rounded(radius)
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .when(selected == Some(index), |d| d.bg(marked))
                        .when_some(on_select.clone(), |d, on_select| {
                            d.cursor_pointer()
                                .when(selected != Some(index), |d| d.hover(|s| s.bg(hovered)))
                                .on_click(move |_, _, cx| on_select.dispatch(index, cx))
                        })
                        .child(row(index))
                })
                .collect::<Vec<_>>()
        })
        .track_scroll(&handle)
        .size_full();
        // The parent may or may not be a flex container.
        div().id(self.id).size_full().flex_1().min_h_0().child(rows)
    }
}

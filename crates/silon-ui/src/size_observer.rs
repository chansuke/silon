use gpui::{
    AnyElement, App, Bounds, IntoElement, ParentElement, Pixels, RenderOnce, Styled, Window,
    canvas, div, prelude::FluentBuilder,
};
use silon_gpui::Dispatcher;

/// The laid-out size of an element, in logical pixels.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct LayoutSize {
    pub width: f32,
    pub height: f32,
}

/// Wraps its children and dispatches their laid-out size whenever it differs
/// from the size the view already knows.
///
/// A view learns its size this way, as an action after layout, instead of
/// reading the window while rendering.
#[derive(IntoElement)]
pub struct SizeObserver {
    current: Option<LayoutSize>,
    on_resize: Dispatcher<LayoutSize>,
    fill: bool,
    grow: bool,
    children: Vec<AnyElement>,
}

impl SizeObserver {
    /// Reports the laid-out size through `on_resize` whenever it differs from
    /// `current`. Pass `None` until the first size has been recorded in state.
    pub fn new(current: impl Into<Option<LayoutSize>>, on_resize: Dispatcher<LayoutSize>) -> Self {
        Self {
            current: current.into(),
            on_resize,
            fill: false,
            grow: false,
            children: Vec::new(),
        }
    }

    /// Takes the full size of its parent.
    pub fn fill(mut self) -> Self {
        self.fill = true;
        self
    }

    /// Takes the remaining space along the parent's main axis.
    pub fn grow(mut self) -> Self {
        self.grow = true;
        self
    }
}

impl ParentElement for SizeObserver {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.children.extend(elements);
    }
}

fn measure(bounds: Bounds<Pixels>) -> LayoutSize {
    let sanitize = |length: Pixels| {
        let value = f32::from(length);
        if value.is_finite() && value > 0. {
            value
        } else {
            0.
        }
    };
    LayoutSize {
        width: sanitize(bounds.size.width),
        height: sanitize(bounds.size.height),
    }
}

impl RenderOnce for SizeObserver {
    fn render(self, _window: &mut Window, _cx: &mut App) -> impl IntoElement {
        let current = self.current;
        let on_resize = self.on_resize;
        let probe = canvas(
            move |bounds, _, cx| {
                let measured = measure(bounds);
                if current != Some(measured) {
                    cx.defer(move |cx| on_resize.dispatch(measured, cx));
                }
            },
            |_, (), _, _| {},
        )
        .absolute()
        .top_0()
        .left_0()
        .size_full();

        div()
            .relative()
            .when(self.fill, |d| d.size_full())
            .when(self.grow, |d| d.flex_1().min_w_0().min_h_0())
            .child(probe)
            .children(self.children)
    }
}

#[cfg(test)]
mod tests {
    use gpui::{point, px, size};

    use super::*;

    #[test]
    fn measure_sanitizes_negative_and_non_finite_lengths() {
        let bounds = |w: f32, h: f32| Bounds::new(point(px(0.), px(0.)), size(px(w), px(h)));

        assert_eq!(
            measure(bounds(800.5, 600.25)),
            LayoutSize {
                width: 800.5,
                height: 600.25,
            }
        );
        assert_eq!(
            measure(bounds(-10., -0.0)),
            LayoutSize {
                width: 0.,
                height: 0.,
            }
        );
        assert_eq!(
            measure(bounds(f32::NAN, f32::INFINITY)),
            LayoutSize {
                width: 0.,
                height: 0.,
            }
        );
    }
}

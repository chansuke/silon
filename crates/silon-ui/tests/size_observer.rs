//! `SizeObserver` reports its laid-out size whenever it changes, without
//! blocking pointer events on its children.

use gpui::{
    AppContext, Bounds, Entity, InteractiveElement, Modifiers, MouseButton, ParentElement, Styled,
    TestAppContext, VisualTestContext, WindowOptions, div, point, px, size,
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use silon_core::{Command, Feature, NoEffects};
use silon_gpui::{Dispatcher, FeatureRoot, FeatureView, Store};
use silon_ui::{LayoutSize, SizeObserver};

struct CanvasFeature;

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct CanvasState {
    size: Option<(f32, f32)>,
    reports: u32,
    clicks: u32,
}

#[derive(Debug, Serialize, Deserialize, JsonSchema)]
enum CanvasAction {
    Resized { width: f32, height: f32 },
    Clicked,
}

impl Feature for CanvasFeature {
    type State = CanvasState;
    type Action = CanvasAction;
    type Effect = silon_core::NoEffect;
    type Subscription = std::convert::Infallible;

    fn update(state: &mut CanvasState, action: CanvasAction) -> Command<Self::Effect> {
        match action {
            CanvasAction::Resized { width, height } => {
                state.size = Some((width, height));
                state.reports += 1;
            }
            CanvasAction::Clicked => {
                state.clicks += 1;
            }
        }
        Command::none()
    }
}

struct CanvasView;

impl FeatureView<CanvasFeature> for CanvasView {
    fn view(
        state: &CanvasState,
        dispatcher: Dispatcher<CanvasAction>,
        _window: &mut gpui::Window,
        _cx: &mut gpui::App,
    ) -> impl gpui::IntoElement + use<> {
        let current = state
            .size
            .map(|(width, height)| LayoutSize { width, height });
        let click = dispatcher.clone();
        SizeObserver::new(
            current,
            dispatcher.map(|size: LayoutSize| CanvasAction::Resized {
                width: size.width,
                height: size.height,
            }),
        )
        .fill()
        .child(
            div()
                .size_full()
                .debug_selector(|| "canvas-child".into())
                .on_mouse_down(MouseButton::Left, move |_, _, cx| {
                    click.dispatch(CanvasAction::Clicked, cx);
                }),
        )
    }
}

type CanvasStore = Store<CanvasFeature, NoEffects>;

fn open(cx: &mut TestAppContext) -> (Entity<CanvasStore>, &mut VisualTestContext) {
    let store = cx.new(|cx| CanvasStore::new(CanvasState::default(), NoEffects, cx));
    let opening = cx.update(|cx| {
        silon_ui::init(cx);
        let store = store.clone();
        cx.open_window(WindowOptions::default(), |_, cx| {
            cx.new(|cx| FeatureRoot::<_, _, CanvasView>::new(store, cx))
        })
    });
    let window = cx.foreground_executor.block_test(opening).unwrap();
    let cx = VisualTestContext::from_window(window.into(), cx).into_mut();
    cx.run_until_parked();
    (store, cx)
}

#[gpui::test]
fn reports_initial_size_once_and_again_when_resized(cx: &mut TestAppContext) {
    let (store, cx) = open(cx);
    let initial = cx.update(|window, _| window.viewport_size());

    // Redrawing at the same size must not dispatch again.
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();

    let state = store.read_with(cx, |store, _| store.state().clone());
    assert_eq!(
        state.size,
        Some((f32::from(initial.width), f32::from(initial.height)))
    );
    assert_eq!(state.reports, 1);

    // Resizing dispatches the new size once.
    cx.simulate_resize(size(px(640.), px(480.)));
    cx.run_until_parked();
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();

    let state = store.read_with(cx, |store, _| store.state().clone());
    assert_eq!(state.size, Some((640., 480.)));
    assert_eq!(state.reports, 2);
}

#[gpui::test]
fn children_keep_exact_bounds_and_receive_pointer_events(cx: &mut TestAppContext) {
    let (store, cx) = open(cx);
    let viewport = cx.update(|window, _| window.viewport_size());
    assert_eq!(
        cx.debug_bounds("canvas-child").unwrap(),
        Bounds::new(point(px(0.), px(0.)), viewport)
    );

    cx.simulate_mouse_down(
        point(px(15.), px(25.)),
        MouseButton::Left,
        Modifiers::none(),
    );
    cx.run_until_parked();
    assert_eq!(store.read_with(cx, |store, _| store.state().clicks), 1);
}

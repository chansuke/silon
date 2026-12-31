mod runner;
mod view;

use gpui::{App, Bounds, TitlebarOptions, WindowBounds, WindowOptions, prelude::*, px, size};
use inspector_core::{Inspector, InspectorAction, InspectorState};
use silon_gpui::{FeatureRoot, Store};
use silon_ui::components;

use runner::InspectorRunner;
use view::InspectorView;

type InspectorStore = Store<Inspector, InspectorRunner>;

/// Where Silon apps serve introspection by default.
const DEFAULT_ADDR: &str = "127.0.0.1:3737";

fn main() {
    let addr = std::env::args().nth(1);
    let addr = addr.unwrap_or_else(|| DEFAULT_ADDR.into());

    gpui_platform::application().run(move |cx: &mut App| {
        silon_ui::init(cx);
        components::init(cx);

        let store =
            cx.new(|cx| InspectorStore::new(InspectorState::new(addr), InspectorRunner, cx));
        store.update(cx, |store, cx| store.dispatch(InspectorAction::Start, cx));

        #[cfg(feature = "introspect")]
        start_introspection(&store, cx);

        let bounds = Bounds::centered(None, size(px(1240.), px(760.)), cx);
        let opening = cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                titlebar: Some(TitlebarOptions {
                    title: Some("Silon Inspector".into()),
                    ..Default::default()
                }),
                ..Default::default()
            },
            |window, cx| {
                let view = cx.new(|cx| FeatureRoot::<_, _, InspectorView>::new(store, cx));
                components::window_root(view, window, cx)
            },
        );
        cx.spawn(async move |_| opening.await.expect("failed to open the inspector window"))
            .detach();

        cx.on_window_closed(|cx, _| {
            if cx.windows().is_empty() {
                cx.quit();
            }
        })
        .detach();
        cx.activate(true);
    });
}

// An app that answers late because nothing has changed is not lost, even
// if its main thread then takes as long as it may to give the history.
#[cfg(feature = "introspect")]
const _: () = assert!(
    silon_introspect::HISTORY_WAIT.as_secs() + silon_introspect::ANSWER_WAIT.as_secs()
        < inspector_core::CHANGE_TIMEOUT.as_secs()
);

#[cfg(feature = "introspect")]
fn start_introspection(store: &gpui::Entity<InspectorStore>, cx: &mut App) {
    let registry = silon_introspect::IntrospectionRegistry::default();
    registry.register(store.update(cx, |store, cx| store.attach_introspection("inspector", cx)));
    silon_introspect::serve(registry);
}

mod file;
mod runner;
mod view;

use gpui::{App, Bounds, TitlebarOptions, WindowBounds, WindowOptions, prelude::*, px, size};
use silon_gpui::{FeatureRoot, Store};
use silon_ui::components;
use timetrack_core::{Timetrack, TimetrackAction, TimetrackState};

use runner::TimetrackRunner;
use view::TimetrackView;

type TimetrackStore = Store<Timetrack, TimetrackRunner>;

fn main() {
    let var = |name| std::env::var(name).ok();
    let file = timetrack_core::data_file(
        var("TIMETRACK_FILE").as_deref(),
        var("XDG_DATA_HOME").as_deref(),
        var("HOME").as_deref(),
    );

    gpui_platform::application().run(move |cx: &mut App| {
        silon_ui::init(cx);
        components::init(cx);

        let runner = TimetrackRunner::new(file);
        let store = cx.new(|cx| TimetrackStore::new(TimetrackState::default(), runner, cx));
        // Attach introspection first, so the history holds `Start` and the
        // effects it asks for.
        #[cfg(feature = "introspect")]
        start_introspection(&store, cx);

        store.update(cx, |store, cx| store.dispatch(TimetrackAction::Start, cx));

        let bounds = Bounds::centered(None, size(px(1100.), px(720.)), cx);
        let opening = cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                titlebar: Some(TitlebarOptions {
                    title: Some("Silon Time Tracker".into()),
                    ..Default::default()
                }),
                ..Default::default()
            },
            |window, cx| {
                let view = cx.new(|cx| FeatureRoot::<_, _, TimetrackView>::new(store, cx));
                components::window_root(view, window, cx)
            },
        );
        cx.spawn(async move |_| {
            opening
                .await
                .expect("failed to open the time tracker window")
        })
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

#[cfg(feature = "introspect")]
fn start_introspection(store: &gpui::Entity<TimetrackStore>, cx: &mut App) {
    let registry = silon_introspect::IntrospectionRegistry::default();
    registry.register(store.update(cx, |store, cx| store.attach_introspection("timetrack", cx)));
    silon_introspect::serve(registry);
}

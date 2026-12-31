//! `List` renders only the rows in view, scrolls to the selected one, and
//! reports clicks.

use std::sync::Mutex;

use gpui::{
    AppContext, Entity, Modifiers, TestAppContext, VisualTestContext, WindowOptions, point, px,
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use silon_core::{Command, Feature, NoEffects};
use silon_gpui::{Dispatcher, FeatureRoot, FeatureView, Store};
use silon_ui::{List, Text};

const ROWS: usize = 10_000;

/// The rows rendered since it was last taken. There is one test, so nothing
/// else adds to it.
static RENDERED: Mutex<Vec<usize>> = Mutex::new(Vec::new());

struct Rows;

#[derive(Debug, Serialize, Deserialize, JsonSchema)]
struct Select(usize);

impl Feature for Rows {
    type State = Option<usize>;
    type Action = Select;
    type Effect = silon_core::NoEffect;
    type Subscription = std::convert::Infallible;

    fn update(selected: &mut Option<usize>, Select(row): Select) -> Command<Self::Effect> {
        *selected = Some(row);
        Command::none()
    }
}

struct RowsView;

impl FeatureView<Rows> for RowsView {
    fn view(
        selected: &Option<usize>,
        dispatcher: Dispatcher<Select>,
        _window: &mut gpui::Window,
        _cx: &mut gpui::App,
    ) -> impl gpui::IntoElement + use<> {
        List::new("rows", ROWS, |row| {
            RENDERED.lock().unwrap().push(row);
            Text::new(format!("row {row}"))
        })
        .selected(*selected)
        .on_select(dispatcher.map(Select))
    }
}

type RowsStore = Store<Rows, NoEffects>;

/// Draws until nothing changes, and returns the rows drawn last.
fn drawn(cx: &mut VisualTestContext) -> Vec<usize> {
    cx.run_until_parked();
    RENDERED.lock().unwrap().clear();
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    let mut rows = std::mem::take(&mut *RENDERED.lock().unwrap());
    rows.sort_unstable();
    rows.dedup();
    rows
}

#[gpui::test]
fn only_rows_in_view_are_drawn_and_the_selected_one_is_among_them(cx: &mut TestAppContext) {
    let store: Entity<RowsStore> = cx.new(|cx| RowsStore::new(None, NoEffects, cx));
    let opening = cx.update(|cx| {
        silon_ui::init(cx);
        let store = store.clone();
        cx.open_window(WindowOptions::default(), |_, cx| {
            cx.new(|cx| FeatureRoot::<_, _, RowsView>::new(store, cx))
        })
    });
    let window = cx.foreground_executor.block_test(opening).unwrap();
    let cx = VisualTestContext::from_window(window.into(), cx).into_mut();

    let top = drawn(cx);
    assert!(top.contains(&0) && top.len() < 200, "{} rows", top.len());

    store.update(cx, |store, cx| store.dispatch(Select(5_000), cx));
    let middle = drawn(cx);
    assert!(middle.contains(&5_000) && middle.len() < 200, "{middle:?}");
    assert!(middle.contains(&4_999) && middle.contains(&5_001));

    cx.simulate_click(point(px(20.), px(5.)), Modifiers::none());
    cx.run_until_parked();
    let clicked = store.read_with(cx, |store, _| store.state().unwrap());
    assert!(
        middle.contains(&clicked) && clicked < 5_000,
        "row {clicked}"
    );
}

//! `TextGrid` reports its size once, and what the mouse does over it.

use gpui::{
    AppContext, Entity, Modifiers, MouseButton, Pixels, Point, ScrollDelta, ScrollEvent,
    TestAppContext, VisualTestContext, WindowOptions, point, px,
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use silon_core::{Command, Feature, NoEffects};
use silon_gpui::{Dispatcher, FeatureRoot, FeatureView, Store};
use silon_ui::{GridMouse, GridMouseKind, GridSize, Span, TextGrid};

struct Grid;

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct GridState {
    size: (u16, u16),
    cell: (u16, u16),
    reports: u32,
    hover: bool,
    mouse: Vec<String>,
    pixels: Vec<(u32, u32)>,
}

#[derive(Debug, Serialize, Deserialize, JsonSchema)]
enum GridAction {
    Fits(GridFit),
    Hover,
    Mouse(String, (u32, u32)),
}

#[derive(Debug, Serialize, Deserialize, JsonSchema)]
struct GridFit {
    size: (u16, u16),
    cell: (u16, u16),
}

impl Feature for Grid {
    type State = GridState;
    type Action = GridAction;
    type Effect = silon_core::NoEffect;
    type Subscription = std::convert::Infallible;

    fn update(state: &mut GridState, action: GridAction) -> Command<Self::Effect> {
        match action {
            GridAction::Fits(GridFit { size, cell }) => {
                state.size = size;
                state.cell = cell;
                state.reports += 1;
            }
            GridAction::Hover => state.hover = true,
            GridAction::Mouse(event, pixel) => {
                state.mouse.push(event);
                state.pixels.push(pixel);
            }
        }
        Command::none()
    }
}

struct GridView;

impl FeatureView<Grid> for GridView {
    fn view(
        state: &GridState,
        dispatcher: Dispatcher<GridAction>,
        _window: &mut gpui::Window,
        _cx: &mut gpui::App,
    ) -> impl gpui::IntoElement + use<> {
        let line = |text: &str| {
            vec![Span {
                text: text.into(),
                ..Span::default()
            }]
        };
        TextGrid::new(vec![line("hello"), line("日本")])
            .fit(
                GridSize {
                    cols: state.size.0,
                    rows: state.size.1,
                    cell_width: state.cell.0,
                    cell_height: state.cell.1,
                },
                dispatcher.map(|size: GridSize| {
                    GridAction::Fits(GridFit {
                        size: (size.cols, size.rows),
                        cell: (size.cell_width, size.cell_height),
                    })
                }),
            )
            .on_mouse("grid", state.hover, dispatcher.map(describe))
    }
}

/// The event, the cell it is over and the nearest edge, and the pixel.
fn describe(mouse: GridMouse) -> GridAction {
    let kind = match mouse.kind {
        GridMouseKind::Press(button) => format!("press {button:?}"),
        GridMouseKind::Release(button) => format!("release {button:?}"),
        GridMouseKind::Move(button) => format!("move {button:?}"),
        GridMouseKind::Wheel(lines) => format!("wheel {lines}"),
    };
    let shift = if mouse.shift { " shift" } else { "" };
    let (cell, edge) = (mouse.cell, mouse.edge);
    GridAction::Mouse(
        format!(
            "{kind} {}:{} {}:{}{shift}",
            cell.row, cell.col, edge.row, edge.col
        ),
        (mouse.pixel.x, mouse.pixel.y),
    )
}

type GridStore = Store<Grid, NoEffects>;

fn open(cx: &mut TestAppContext) -> (Entity<GridStore>, &mut VisualTestContext) {
    let store = cx.new(|cx| GridStore::new(GridState::default(), NoEffects, cx));
    let opening = cx.update(|cx| {
        silon_ui::init(cx);
        let store = store.clone();
        cx.open_window(WindowOptions::default(), |_, cx| {
            cx.new(|cx| FeatureRoot::<_, _, GridView>::new(store, cx))
        })
    });
    let window = cx.foreground_executor.block_test(opening).unwrap();
    let cx = VisualTestContext::from_window(window.into(), cx).into_mut();
    cx.run_until_parked();
    (store, cx)
}

#[gpui::test]
fn the_size_that_fits_is_reported_once(cx: &mut TestAppContext) {
    let (store, cx) = open(cx);
    // Draw again with the reported size; nothing new should be reported.
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();

    let state = store.read_with(cx, |store, _| store.state().clone());
    let (cols, rows) = state.size;
    assert!(cols > 1 && rows > 1, "reported {:?}", state.size);
    // 8.4px by 18px, as `place` says, in whole pixels.
    assert_eq!(state.cell, (8, 18));
    assert_eq!(state.reports, 1);
}

fn events(store: &Entity<GridStore>, cx: &mut VisualTestContext) -> Vec<String> {
    cx.run_until_parked();
    store.read_with(cx, |store, _| store.state().mouse.clone())
}

/// A place on `row`. Rows are 18px high at the default 14px text, and the
/// test font advances 0.6em, 8.4px, per character.
fn place(x: f32, row: f32) -> Point<Pixels> {
    point(px(x), px(18. * row + 9.))
}

#[gpui::test]
fn wheel_events_become_whole_lines(cx: &mut TestAppContext) {
    let (store, cx) = open(cx);
    let wheel = |y: f32| ScrollEvent {
        position: place(20., 1.),
        delta: ScrollDelta::Lines(point(0., y)),
        ..Default::default()
    };

    cx.simulate_event(wheel(2.));
    cx.simulate_event(wheel(-0.5));
    cx.simulate_event(wheel(-0.5));

    let wheels: Vec<String> = events(&store, cx)
        .iter()
        .map(|event| event.split(':').next().unwrap().to_owned())
        .collect();
    assert_eq!(wheels, ["wheel -2 1", "wheel 1 1"]);
}

#[gpui::test]
fn a_press_is_over_a_cell_and_near_one_of_its_sides(cx: &mut TestAppContext) {
    let (store, cx) = open(cx);
    for x in [3., 5., 11., 13.] {
        cx.simulate_mouse_down(place(x, 0.), MouseButton::Left, Modifiers::none());
        cx.simulate_mouse_up(place(x, 0.), MouseButton::Left, Modifiers::none());
    }

    let presses: Vec<String> = events(&store, cx).into_iter().step_by(2).collect();
    assert_eq!(
        presses,
        [
            "press Left 0:0 0:0",
            "press Left 0:0 0:1",
            "press Left 0:1 0:1",
            "press Left 0:1 0:2",
        ]
    );
}

#[gpui::test]
fn cells_go_on_past_the_end_of_a_line_and_stop_at_the_last_row(cx: &mut TestAppContext) {
    let (store, cx) = open(cx);
    // "hello" ends at 42px.
    cx.simulate_mouse_down(place(43., 0.), MouseButton::Right, Modifiers::shift());
    cx.simulate_mouse_down(place(60., 0.), MouseButton::Middle, Modifiers::none());
    cx.simulate_mouse_down(place(1., 5.), MouseButton::Left, Modifiers::none());

    assert_eq!(
        events(&store, cx),
        [
            "press Right 0:5 0:5 shift",
            "press Middle 0:7 0:7",
            "press Left 1:0 1:0",
        ]
    );
}

#[gpui::test]
fn pixels_count_whole_pixels_per_cell_and_stay_in_the_cell(cx: &mut TestAppContext) {
    let (store, cx) = open(cx);
    // 13px is 1.55 cells of 8.4px, so 12px in cells of 8px: still cell 1.
    cx.simulate_mouse_down(place(13., 0.), MouseButton::Left, Modifiers::none());
    // Below the grid, so on the last row, at its bottom pixel.
    cx.simulate_mouse_down(place(1., 5.), MouseButton::Right, Modifiers::none());

    assert_eq!(
        events(&store, cx),
        ["press Left 0:1 0:2", "press Right 1:0 1:0"]
    );
    let pixels = store.read_with(cx, |store, _| store.state().pixels.clone());
    assert_eq!(pixels, [(12, 9), (0, 35)]);
}

#[gpui::test]
fn a_drag_reports_each_new_place_once_until_the_release(cx: &mut TestAppContext) {
    let (store, cx) = open(cx);
    let left = Some(MouseButton::Left);
    cx.simulate_mouse_down(place(1., 0.), MouseButton::Left, Modifiers::none());
    for x in [2., 9., 10.] {
        cx.simulate_mouse_move(place(x, 0.), left, Modifiers::none());
    }
    // Outside the window, so also outside the grid.
    cx.simulate_mouse_up(point(px(-5.), px(9.)), MouseButton::Left, Modifiers::none());

    assert_eq!(
        events(&store, cx),
        [
            "press Left 0:0 0:0",
            "move Some(Left) 0:1 0:1",
            "release Left 0:0 0:0",
        ]
    );
}

#[gpui::test]
fn buttons_pressed_elsewhere_are_not_reported(cx: &mut TestAppContext) {
    let (store, cx) = open(cx);
    cx.update(|_, cx| store.update(cx, |store, cx| store.dispatch(GridAction::Hover, cx)));
    cx.run_until_parked();

    cx.simulate_mouse_move(place(9., 0.), Some(MouseButton::Left), Modifiers::none());
    cx.simulate_mouse_up(place(9., 0.), MouseButton::Left, Modifiers::none());

    assert!(events(&store, cx).is_empty());
}

#[gpui::test]
fn moves_without_a_button_are_reported_only_when_asked_for(cx: &mut TestAppContext) {
    let (store, cx) = open(cx);
    cx.simulate_mouse_move(place(1., 0.), None, Modifiers::none());
    assert!(events(&store, cx).is_empty());

    cx.update(|_, cx| store.update(cx, |store, cx| store.dispatch(GridAction::Hover, cx)));
    cx.run_until_parked();
    for x in [9., 10., 17.] {
        cx.simulate_mouse_move(place(x, 0.), None, Modifiers::none());
    }
    assert_eq!(
        events(&store, cx),
        ["move None 0:1 0:1", "move None 0:2 0:2"]
    );
}

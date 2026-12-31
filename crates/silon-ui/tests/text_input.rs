//! `TextInput` reports user edits and submits, and writes values that change
//! in state into the field without reporting them back.

use std::cell::RefCell;

use gpui::{
    AppContext, Entity, EntityInputHandler, Modifiers, TestAppContext, VisualTestContext,
    WindowOptions, point, px,
};
use gpui_component::input::InputState;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use silon_core::{Command, Feature, NoEffects};
use silon_gpui::{Dispatcher, FeatureRoot, FeatureView, Store};
use silon_ui::components::{self, TextInput};

struct Note;

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct NoteState {
    draft: String,
    /// Every action received, in order.
    log: Vec<String>,
}

#[derive(Debug, Serialize, Deserialize, JsonSchema)]
enum NoteAction {
    Draft(String),
    Submit(String),
    /// Changes nothing the view shows, but renders the view again.
    Tick,
}

impl Feature for Note {
    type State = NoteState;
    type Action = NoteAction;
    type Effect = silon_core::NoEffect;
    type Subscription = std::convert::Infallible;

    fn update(state: &mut NoteState, action: NoteAction) -> Command<Self::Effect> {
        state.log.push(format!("{action:?}"));
        match action {
            NoteAction::Draft(text) => state.draft = text,
            NoteAction::Submit(_) => state.draft.clear(),
            NoteAction::Tick => {}
        }
        Command::none()
    }
}

struct NoteView;

impl FeatureView<Note> for NoteView {
    fn view(
        state: &NoteState,
        dispatcher: Dispatcher<NoteAction>,
        _window: &mut gpui::Window,
        _cx: &mut gpui::App,
    ) -> impl gpui::IntoElement + use<> {
        TextInput::new("draft", state.draft.clone())
            .on_change(dispatcher.map(NoteAction::Draft))
            .on_submit(dispatcher.map(NoteAction::Submit))
    }
}

type NoteStore = Store<Note, NoEffects>;

thread_local! {
    /// The field's gpui-component state, to drive IME calls the test
    /// platform cannot type.
    static FIELD: RefCell<Option<Entity<InputState>>> = const { RefCell::new(None) };
}

fn open(cx: &mut TestAppContext) -> (Entity<NoteStore>, &mut VisualTestContext) {
    let store = cx.new(|cx| NoteStore::new(NoteState::default(), NoEffects, cx));
    let opening = cx.update(|cx| {
        silon_ui::init(cx);
        components::init(cx);
        cx.observe_new::<InputState>(|_, _, cx| {
            let field = cx.entity();
            FIELD.with(|slot| *slot.borrow_mut() = Some(field));
        })
        .detach();
        let store = store.clone();
        cx.open_window(WindowOptions::default(), |window, cx| {
            let view = cx.new(|cx| FeatureRoot::<_, _, NoteView>::new(store, cx));
            components::window_root(view, window, cx)
        })
    });
    let window = cx.foreground_executor.block_test(opening).unwrap();
    let cx = VisualTestContext::from_window(window.into(), cx).into_mut();
    cx.run_until_parked();
    (store, cx)
}

/// Focuses the field by clicking it; it is the only element in the window.
fn focus_field(cx: &mut VisualTestContext) {
    cx.simulate_click(point(px(40.), px(12.)), Modifiers::none());
    let focused = cx.update(|window, cx| window.focused(cx).is_some());
    assert!(focused, "the text field did not take focus");
}

fn state(store: &Entity<NoteStore>, cx: &mut VisualTestContext) -> NoteState {
    store.read_with(cx, |store, _| store.state().clone())
}

#[gpui::test]
fn edits_and_submits_are_dispatched(cx: &mut TestAppContext) {
    let (store, cx) = open(cx);

    focus_field(cx);
    cx.simulate_input("hi");
    // A simulated "enter" keystroke also types "\n" after the single-line
    // input lets it propagate, which only the test platform does. Dispatch
    // the action the "enter" binding maps to instead.
    cx.dispatch_action(gpui_component::input::Enter {
        secondary: false,
        shift: false,
    });
    cx.run_until_parked();

    let state = state(&store, cx);
    assert_eq!(
        state.log,
        [r#"Draft("h")"#, r#"Draft("hi")"#, r#"Submit("hi")"#]
    );
    assert_eq!(state.draft, "");
}

#[gpui::test]
fn values_from_state_are_not_reported_back(cx: &mut TestAppContext) {
    let (store, cx) = open(cx);

    store.update(cx, |store, cx| {
        store.dispatch(NoteAction::Draft("from agent".into()), cx)
    });
    cx.run_until_parked();

    // The field now holds the value, so typing at its end appends to it.
    focus_field(cx);
    cx.simulate_keystrokes("end");
    cx.simulate_input("!");
    cx.run_until_parked();

    let state = state(&store, cx);
    assert_eq!(
        state.log,
        [r#"Draft("from agent")"#, r#"Draft("from agent!")"#]
    );
}

fn field() -> Entity<InputState> {
    FIELD.with(|slot| slot.borrow().clone().expect("no text field was created"))
}

/// The field's text and the range the IME is composing, if any.
fn field_text(cx: &mut VisualTestContext) -> (String, Option<std::ops::Range<usize>>) {
    let field = field();
    cx.update(|window, cx| {
        field.update(cx, |field, cx| {
            (
                field.value().to_string(),
                field.marked_text_range(window, cx),
            )
        })
    })
}

fn compose(text: &str, cx: &mut VisualTestContext) {
    let field = field();
    cx.update(|window, cx| {
        field.update(cx, |field, cx| {
            field.replace_and_mark_text_in_range(None, text, None, window, cx)
        })
    });
    cx.run_until_parked();
}

fn commit(text: &str, cx: &mut VisualTestContext) {
    let field = field();
    cx.update(|window, cx| {
        field.update(cx, |field, cx| {
            field.replace_text_in_range(None, text, window, cx)
        })
    });
    cx.run_until_parked();
}

#[gpui::test]
fn ime_composition_survives_a_render(cx: &mut TestAppContext) {
    let (store, cx) = open(cx);

    focus_field(cx);
    cx.simulate_input("a");
    compose("に", cx);
    store.update(cx, |store, cx| store.dispatch(NoteAction::Tick, cx));
    cx.run_until_parked();

    assert_eq!(field_text(cx), ("aに".to_string(), Some(1..2)));
}

#[gpui::test]
fn ime_commits_where_the_cursor_is(cx: &mut TestAppContext) {
    let (store, cx) = open(cx);

    focus_field(cx);
    cx.simulate_input("abc");
    cx.simulate_keystrokes("home right");
    compose("に", cx);
    commit("日", cx);

    assert_eq!(state(&store, cx).draft, "a日bc");
    assert_eq!(field_text(cx), ("a日bc".to_string(), None));
}

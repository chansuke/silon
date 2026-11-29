//! A runner can use the app on the main thread, and do the rest in the
//! background.

use gpui::{App, AppContext, ClipboardItem, TestAppContext};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use silon_core::{BoxFuture, BoxStream, Command, Feature};
use silon_gpui::{AppEffectRunner, Store};

struct Notes;

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct NotesState {
    log: Vec<String>,
}

#[derive(Debug, Serialize, Deserialize, JsonSchema)]
enum NotesAction {
    CopyAndSave(String),
    Done(String),
}

#[derive(Debug)]
enum NotesEffect {
    Copy(String),
    Save(String),
}

impl Feature for Notes {
    type State = NotesState;
    type Action = NotesAction;
    type Effect = NotesEffect;
    type Subscription = std::convert::Infallible;

    fn update(state: &mut NotesState, action: NotesAction) -> Command<NotesEffect> {
        match action {
            NotesAction::CopyAndSave(text) => Command::batch([
                Command::perform(NotesEffect::Copy(text.clone())),
                Command::perform(NotesEffect::Save(text)),
            ]),
            NotesAction::Done(what) => {
                state.log.push(what);
                Command::none()
            }
        }
    }
}

/// Copies on the main thread and saves in the background.
struct Desk;

impl AppEffectRunner<Notes> for Desk {
    fn run(&self, effect: NotesEffect, cx: &mut App) -> BoxFuture<'static, Option<NotesAction>> {
        let done = match effect {
            NotesEffect::Copy(text) => {
                cx.write_to_clipboard(ClipboardItem::new_string(text.clone()));
                format!("copied {text}")
            }
            NotesEffect::Save(text) => format!("saved {text}"),
        };
        Box::pin(async move { Some(NotesAction::Done(done)) })
    }

    fn subscribe(&self, subscription: std::convert::Infallible) -> BoxStream<'static, NotesAction> {
        match subscription {}
    }
}

#[gpui::test]
fn a_runner_uses_the_app_at_once_and_follows_up_later(cx: &mut TestAppContext) {
    let store = cx.new(|cx| Store::new(NotesState::default(), Desk, cx));

    store.update(cx, |store, cx| {
        store.dispatch(NotesAction::CopyAndSave("hi".into()), cx);
        assert!(store.state().log.is_empty());
    });
    assert_eq!(
        cx.read_from_clipboard().and_then(|item| item.text()),
        Some("hi".into())
    );
    cx.run_until_parked();

    let mut log = store.read_with(cx, |store, _| store.state().log.clone());
    log.sort();
    assert_eq!(log, ["copied hi", "saved hi"]);
}

//! `WindowSlot` lets an `AppEffectRunner` reach its window, even when an
//! effect is triggered from an event handler on that window.

use gpui::{
    App, AppContext, InteractiveElement, IntoElement, Modifiers, MouseButton, PromptLevel, Styled,
    TestAppContext, VisualTestContext, Window, WindowOptions, div, point, px,
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use silon_core::{BoxFuture, BoxStream, Command, Feature};
use silon_gpui::{AppEffectRunner, Dispatcher, FeatureRoot, FeatureView, Store, WindowSlot};

struct Doc;

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct DocState {
    prompt_answer: Option<usize>,
    missing: u32,
}

#[derive(Debug, Serialize, Deserialize, JsonSchema)]
enum DocAction {
    AskToClose,
    Answered(Option<usize>),
    SetTitle(String),
    Close,
}

#[derive(Debug)]
enum DocEffect {
    PromptClose,
    SetTitle(String),
    Close,
}

impl Feature for Doc {
    type State = DocState;
    type Action = DocAction;
    type Effect = DocEffect;
    type Subscription = std::convert::Infallible;

    fn update(state: &mut DocState, action: DocAction) -> Command<DocEffect> {
        match action {
            DocAction::AskToClose => Command::perform(DocEffect::PromptClose),
            DocAction::Answered(Some(choice)) => {
                state.prompt_answer = Some(choice);
                if choice == 0 {
                    Command::perform(DocEffect::Close)
                } else {
                    Command::none()
                }
            }
            DocAction::Answered(None) => {
                state.missing += 1;
                Command::none()
            }
            DocAction::SetTitle(title) => Command::perform(DocEffect::SetTitle(title)),
            DocAction::Close => Command::perform(DocEffect::Close),
        }
    }
}

struct DocRunner {
    window: WindowSlot,
}

impl AppEffectRunner<Doc> for DocRunner {
    fn run(&self, effect: DocEffect, cx: &mut App) -> BoxFuture<'static, Option<DocAction>> {
        match effect {
            DocEffect::PromptClose => {
                let prompt = self.window.request(cx, |window, cx| {
                    window.prompt(
                        PromptLevel::Warning,
                        "Close window?",
                        None,
                        &["Close", "Cancel"],
                        cx,
                    )
                });
                Box::pin(async move {
                    let answer = match prompt.await {
                        Some(rx) => rx.await.ok(),
                        None => None,
                    };
                    Some(DocAction::Answered(answer))
                })
            }
            DocEffect::SetTitle(title) => {
                self.window
                    .defer(cx, move |window, _| window.set_window_title(&title));
                Box::pin(async { None })
            }
            DocEffect::Close => {
                self.window.defer(cx, |window, _| window.remove_window());
                Box::pin(async { None })
            }
        }
    }

    fn subscribe(&self, subscription: std::convert::Infallible) -> BoxStream<'static, DocAction> {
        match subscription {}
    }
}

struct DocView;

impl FeatureView<Doc> for DocView {
    fn view(
        _state: &DocState,
        dispatcher: Dispatcher<DocAction>,
        _window: &mut Window,
        _cx: &mut App,
    ) -> impl IntoElement + use<> {
        div()
            .size_full()
            .on_mouse_down(MouseButton::Left, move |_, _, cx| {
                dispatcher.dispatch(DocAction::AskToClose, cx);
            })
    }
}

#[gpui::test]
fn prompt_and_close_work_when_triggered_from_a_window_event(cx: &mut TestAppContext) {
    let slot = WindowSlot::new();
    assert_eq!(format!("{slot:?}"), "WindowSlot(None)");
    let store = cx.new(|cx| {
        Store::new(
            DocState::default(),
            DocRunner {
                window: slot.clone(),
            },
            cx,
        )
    });
    let opening = cx.update(|cx| {
        let store = store.clone();
        cx.open_window(WindowOptions::default(), |_, cx| {
            cx.new(|cx| FeatureRoot::<_, _, DocView>::new(store, cx))
        })
    });
    let window = cx.foreground_executor.block_test(opening).unwrap();
    slot.set(window);
    assert!(slot.get() == Some(window.into()));
    assert_eq!(
        format!("{slot:?}"),
        format!("WindowSlot(Some({:?}))", window.window_id())
    );

    let cx = VisualTestContext::from_window(window.into(), cx).into_mut();
    cx.run_until_parked();

    // Trigger `AskToClose` from an event handler while GPUI holds the window.
    cx.simulate_mouse_down(
        point(px(10.), px(10.)),
        MouseButton::Left,
        Modifiers::none(),
    );
    cx.run_until_parked();
    assert!(cx.has_pending_prompt());

    cx.simulate_prompt_answer("Close");
    cx.run_until_parked();

    let state = store.read_with(cx, |store, _| store.state().clone());
    assert_eq!(state.prompt_answer, Some(0));
    assert_eq!(state.missing, 0);
    assert!(cx.windows().is_empty());

    // Further effects after the window has closed resolve to `None` cleanly.
    store.update(cx, |store, cx| {
        store.dispatch(DocAction::SetTitle("after close".into()), cx);
        store.dispatch(DocAction::AskToClose, cx);
    });
    cx.run_until_parked();
    assert_eq!(store.read_with(cx, |store, _| store.state().missing), 1);
}

#[gpui::test]
fn an_empty_or_cleared_slot_does_nothing_and_resolves_to_none(cx: &mut TestAppContext) {
    let slot = WindowSlot::new();
    assert_eq!(format!("{slot:?}"), "WindowSlot(None)");
    let store = cx.new(|cx| {
        Store::new(
            DocState::default(),
            DocRunner {
                window: slot.clone(),
            },
            cx,
        )
    });

    store.update(cx, |store, cx| {
        store.dispatch(DocAction::SetTitle("before open".into()), cx);
        store.dispatch(DocAction::AskToClose, cx);
    });
    cx.run_until_parked();
    assert_eq!(store.read_with(cx, |store, _| store.state().missing), 1);

    let opening = cx.update(|cx| {
        let store = store.clone();
        cx.open_window(WindowOptions::default(), |_, cx| {
            cx.new(|cx| FeatureRoot::<_, _, DocView>::new(store, cx))
        })
    });
    let window = cx.foreground_executor.block_test(opening).unwrap();
    slot.set(window);
    slot.clear();
    assert!(slot.get().is_none());

    store.update(cx, |store, cx| {
        store.dispatch(DocAction::AskToClose, cx);
    });
    cx.run_until_parked();
    assert_eq!(store.read_with(cx, |store, _| store.state().missing), 2);
}

//! Checks that introspection commands go through the store on the GPUI side.

use std::panic::{AssertUnwindSafe, catch_unwind};

use futures::FutureExt;
use gpui::{AppContext, TestAppContext};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::json;
use silon_core::{BoxFuture, BoxStream, Command, EffectRunner, Feature};
use silon_gpui::Store;

struct Toggle;

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct ToggleState {
    on: bool,
}

#[derive(Debug, Serialize, Deserialize, JsonSchema)]
enum ToggleAction {
    Flip,
}

impl Feature for Toggle {
    type State = ToggleState;
    type Action = ToggleAction;
    type Effect = ();
    type Subscription = std::convert::Infallible;

    fn update(state: &mut ToggleState, ToggleAction::Flip: ToggleAction) -> Command<()> {
        state.on = !state.on;
        Command::none()
    }
}

struct NoEffects;

impl EffectRunner<Toggle> for NoEffects {
    fn run(&self, (): ()) -> BoxFuture<'static, Option<ToggleAction>> {
        Box::pin(async { None })
    }

    fn subscribe(
        &self,
        subscription: std::convert::Infallible,
    ) -> BoxStream<'static, ToggleAction> {
        match subscription {}
    }
}

#[gpui::test]
fn handle_reads_dispatches_and_describes_the_store(cx: &mut TestAppContext) {
    let store = cx.new(|cx| Store::<Toggle, NoEffects>::new(ToggleState::default(), NoEffects, cx));
    let handle = store.update(cx, |store, cx| store.attach_introspection("toggle", cx));
    assert_eq!(handle.name(), "toggle");

    let state = cx.background_executor.block_test(handle.get_state());
    assert_eq!(state, Ok(json!({ "on": false })));

    let state = cx
        .background_executor
        .block_test(handle.dispatch_json(json!("Flip")));
    assert_eq!(state, Ok(json!({ "on": true })));
    assert!(store.read_with(cx, |store, _| store.state().on));

    let rejected = cx
        .background_executor
        .block_test(handle.dispatch_json(json!("Explode")));
    assert!(rejected.unwrap_err().starts_with("invalid action:"));

    let schema = cx
        .background_executor
        .block_test(handle.get_schema())
        .unwrap();
    assert_eq!(schema["title"], "ToggleAction");
}

/// The server answers 503 and stops waiting when the main thread is busy.
/// The action must not be applied once it is free, or a client that retries
/// would apply it twice.
#[gpui::test]
fn a_dispatch_nobody_waits_for_any_more_is_dropped(cx: &mut TestAppContext) {
    let store = cx.new(|cx| Store::<Toggle, NoEffects>::new(ToggleState::default(), NoEffects, cx));
    let handle = store.update(cx, |store, cx| store.attach_introspection("toggle", cx));

    // The first poll sends the command; dropping the request stops waiting.
    assert_eq!(handle.dispatch_json(json!("Flip")).now_or_never(), None);
    cx.run_until_parked();

    assert!(!store.read_with(cx, |store, _| store.state().on));
    let history = cx.background_executor.block_test(handle.get_history());
    assert_eq!(history.unwrap()["entries"], json!([]));
}

/// Adds numbers; `AddLater(n)` adds `n` through an effect.
struct Sum;

#[derive(Debug, Serialize, Deserialize, JsonSchema)]
enum SumAction {
    Add(i64),
    AddLater(i64),
    /// Panics, as a bug in `update` would.
    Fail,
}

impl Feature for Sum {
    type State = i64;
    type Action = SumAction;
    type Effect = i64;
    type Subscription = std::convert::Infallible;

    fn update(total: &mut i64, action: SumAction) -> Command<i64> {
        match action {
            SumAction::Add(n) => {
                *total += n;
                Command::none()
            }
            SumAction::AddLater(n) => Command::perform(n),
            SumAction::Fail => panic!("cannot add"),
        }
    }
}

struct AddRunner;

impl EffectRunner<Sum> for AddRunner {
    fn run(&self, n: i64) -> BoxFuture<'static, Option<SumAction>> {
        Box::pin(async move { Some(SumAction::Add(n)) })
    }

    fn subscribe(&self, subscription: std::convert::Infallible) -> BoxStream<'static, SumAction> {
        match subscription {}
    }
}

#[gpui::test]
fn history_records_ui_effect_and_handle_actions_from_attach(cx: &mut TestAppContext) {
    let store = cx.new(|cx| Store::<Sum, AddRunner>::new(0, AddRunner, cx));
    // Dispatched before attach, so part of the base rather than the history.
    store.update(cx, |store, cx| store.dispatch(SumAction::Add(100), cx));
    let handle = store.update(cx, |store, cx| store.attach_introspection("sum", cx));

    store.update(cx, |store, cx| store.dispatch(SumAction::AddLater(2), cx));
    cx.run_until_parked();
    let state = cx
        .background_executor
        .block_test(handle.dispatch_json(json!({ "Add": 3 })));
    assert_eq!(state, Ok(json!(105)));

    let history = cx.background_executor.block_test(handle.get_history());
    assert_eq!(
        history,
        Ok(json!({
            "base": 100,
            "dropped": 0,
            "revision": 3,
            "entries": [
                { "seq": 0, "action": { "AddLater": 2 }, "effects": [2] },
                { "seq": 1, "action": { "Add": 2 }, "effects": [] },
                { "seq": 2, "action": { "Add": 3 }, "effects": [] },
            ],
        }))
    );

    let replay = |through| cx.background_executor.block_test(handle.replay(through));
    assert_eq!(
        replay(None),
        Ok(json!({ "state": 105, "through": null, "matches_current": true }))
    );
    assert_eq!(
        replay(Some(1)),
        Ok(json!({ "state": 102, "through": 1, "matches_current": false }))
    );
    assert_eq!(
        replay(Some(3)),
        Err("entry 3 has not been recorded".to_string())
    );
    // Replay leaves the live store alone.
    assert_eq!(store.read_with(cx, |store, _| *store.state()), 105);
}

#[gpui::test]
fn a_panic_in_update_is_left_for_the_next_run(cx: &mut TestAppContext) {
    let name = "sum-that-panics";
    std::fs::remove_file(silon_gpui::crash_file(name)).ok();
    let store = cx.new(|cx| Store::<Sum, AddRunner>::new(0, AddRunner, cx));
    let handle = store.update(cx, |store, cx| store.attach_introspection(name, cx));
    assert_eq!(handle.crash(), None);
    store.update(cx, |store, cx| store.dispatch(SumAction::Add(2), cx));

    let failed = catch_unwind(AssertUnwindSafe(|| {
        store.update(cx, |store, cx| store.dispatch(SumAction::Fail, cx));
    }));
    assert!(failed.is_err(), "the panic goes on");

    // The next run of the app.
    let store = cx.new(|cx| Store::<Sum, AddRunner>::new(0, AddRunner, cx));
    let handle = store.update(cx, |store, cx| store.attach_introspection(name, cx));
    assert_eq!(
        handle.crash(),
        Some(&json!({
            "history": {
                "base": 0,
                "dropped": 0,
                "revision": 1,
                "entries": [{ "seq": 0, "action": { "Add": 2 }, "effects": [] }],
            },
            "panicked": { "action": "Fail", "message": "cannot add" },
        }))
    );
    assert!(!silon_gpui::crash_file(name).exists(), "it is served once");
}

/// Adds later, but panics on a negative number, as a bug in a runner would.
struct FragileRunner;

impl EffectRunner<Sum> for FragileRunner {
    fn run(&self, n: i64) -> BoxFuture<'static, Option<SumAction>> {
        Box::pin(async move {
            assert!(n >= 0, "cannot add {n} later");
            Some(SumAction::Add(n))
        })
    }

    fn subscribe(&self, subscription: std::convert::Infallible) -> BoxStream<'static, SumAction> {
        match subscription {}
    }
}

/// The text of a panic payload.
fn panic_text(payload: &(dyn std::any::Any + Send)) -> String {
    payload
        .downcast_ref::<String>()
        .cloned()
        .or_else(|| payload.downcast_ref::<&str>().map(|text| text.to_string()))
        .unwrap_or_default()
}

#[gpui::test]
fn a_panic_in_an_effect_is_left_for_the_next_run(cx: &mut TestAppContext) {
    let name = "sum-whose-effect-panics";
    std::fs::remove_file(silon_gpui::crash_file(name)).ok();
    let store = cx.new(|cx| Store::<Sum, FragileRunner>::new(0, FragileRunner, cx));
    store.update(cx, |store, cx| store.attach_introspection(name, cx));
    store.update(cx, |store, cx| store.dispatch(SumAction::AddLater(-1), cx));

    let failed = catch_unwind(AssertUnwindSafe(|| cx.run_until_parked()));
    let payload = failed.expect_err("the panic goes on");
    assert_eq!(panic_text(payload.as_ref()), "cannot add -1 later");

    // The next run of the app.
    let store = cx.new(|cx| Store::<Sum, FragileRunner>::new(0, FragileRunner, cx));
    let handle = store.update(cx, |store, cx| store.attach_introspection(name, cx));
    assert_eq!(
        handle.crash(),
        Some(&json!({
            "history": {
                "base": 0,
                "dropped": 0,
                "revision": 1,
                "entries": [{ "seq": 0, "action": { "AddLater": -1 }, "effects": [-1] }],
            },
            "panicked": { "action": null, "message": "an effect panicked: cannot add -1 later" },
        }))
    );
}

#[gpui::test]
fn history_keeps_the_last_capacity_actions(cx: &mut TestAppContext) {
    let store = cx.new(|cx| Store::<Sum, AddRunner>::new(0, AddRunner, cx));
    let handle = store.update(cx, |store, cx| store.attach_introspection("sum", cx));
    let extra = 3;
    for n in 1..=(silon_gpui::HISTORY_CAPACITY as i64 + extra) {
        store.update(cx, |store, cx| store.dispatch(SumAction::Add(n), cx));
    }

    let history = cx
        .background_executor
        .block_test(handle.get_history())
        .unwrap();
    assert_eq!(history["base"], json!(1 + 2 + 3));
    assert_eq!(history["dropped"], json!(extra));
    assert_eq!(
        history["entries"].as_array().unwrap().len(),
        silon_gpui::HISTORY_CAPACITY
    );
    assert_eq!(
        history["entries"][0],
        json!({ "seq": 3, "action": { "Add": 4 }, "effects": [] })
    );

    let replayed = cx
        .background_executor
        .block_test(handle.replay(None))
        .unwrap();
    assert_eq!(replayed["matches_current"], json!(true));
}

/// Keeps the last number it was given.
struct Last;

#[derive(Debug, Serialize, Deserialize, JsonSchema)]
struct Put(i64);

impl Feature for Last {
    type State = i64;
    type Action = Put;
    type Effect = ();
    type Subscription = std::convert::Infallible;

    fn update(last: &mut i64, Put(n): Put) -> Command<()> {
        *last = n;
        Command::none()
    }

    fn coalesce_key(_: &Put) -> Option<String> {
        Some("put".into())
    }
}

impl EffectRunner<Last> for NoEffects {
    fn run(&self, (): ()) -> BoxFuture<'static, Option<Put>> {
        Box::pin(async { None })
    }

    fn subscribe(&self, subscription: std::convert::Infallible) -> BoxStream<'static, Put> {
        match subscription {}
    }
}

#[gpui::test]
fn a_wait_ends_when_the_history_changes_or_the_store_is_gone(cx: &mut TestAppContext) {
    let store = cx.new(|cx| Store::<Last, NoEffects>::new(0, NoEffects, cx));
    let handle = store.update(cx, |store, cx| store.attach_introspection("last", cx));
    let executor = cx.background_executor.clone();
    let wait = |revision| {
        let handle = handle.clone();
        executor.spawn(async move { handle.history_changed(revision).await })
    };

    // The second action takes the place of the first, under the same seq.
    for revision in 0..2 {
        let mut changed = wait(revision);
        cx.run_until_parked();
        assert_eq!((&mut changed).now_or_never(), None, "nothing has changed");
        store.update(cx, |store, cx| store.dispatch(Put(revision as i64), cx));
        assert_eq!(cx.background_executor.block_test(changed), Ok(()));
    }
    let history = cx
        .background_executor
        .block_test(handle.get_history())
        .unwrap();
    assert_eq!(history["revision"], json!(2));
    assert_eq!(
        history["entries"],
        json!([{ "seq": 0, "action": 1, "effects": [] }])
    );

    let gone = wait(2);
    cx.run_until_parked();
    drop(store);
    // GPUI releases dropped entities at the end of the next update.
    cx.update(|_| {});
    assert_eq!(
        cx.background_executor.block_test(gone),
        Err("store `last` is no longer running".to_string())
    );
}

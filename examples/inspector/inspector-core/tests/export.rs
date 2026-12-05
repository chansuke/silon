//! The test that the inspector copies compiles and passes.

use counter_core::{CounterFeature as MyFeature, CounterState};
use inspector_core::Entry;
use inspector_core::export::test_source;
use serde_json::json;
use silon_core::TestHarness;

// What the inspector copies, which needs only `MyFeature` from above.
include!("recorded_counter.in");

#[test]
fn the_test_above_is_what_the_inspector_copies() {
    let mut harness = TestHarness::<MyFeature>::new(CounterState::default());
    let base = serde_json::to_value(&harness.state).unwrap();
    let actions = [
        json!("Increment"),
        json!({ "RequestAsyncAdd": 5 }),
        json!({ "RequestAsyncAdd": 9 }),
        json!({ "AsyncAddCompleted": 5 }),
    ];
    let mut entries = Vec::new();
    for (seq, action) in (0..).zip(actions) {
        harness.send(serde_json::from_value(action.clone()).unwrap());
        let effects = Some(serde_json::to_value(harness.take_effects()).unwrap());
        entries.push(Entry {
            seq,
            action,
            effects,
        });
    }
    let after = serde_json::to_value(&harness.state).unwrap();

    assert_eq!(
        test_source("counter", &base, &entries, &after),
        include_str!("recorded_counter.in")
    );
}

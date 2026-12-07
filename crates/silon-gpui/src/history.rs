//! The actions a [`Store`](crate::Store) has dispatched since introspection
//! was attached, stored as JSON so that agents can read and replay them.

use std::path::PathBuf;

use serde::Serialize;
use serde_json::{Value, json};
use silon_core::{Feature, History};
use tokio::sync::watch;

/// Number of actions a store keeps before folding the oldest into the base.
pub const HISTORY_CAPACITY: usize = 256;

/// Number of bytes of JSON the listed actions and effects may take before the
/// oldest are folded into the base. The newest action is listed whatever its
/// size.
pub const HISTORY_BYTES: usize = 8 << 20;

/// A [`History`] of actions serialized as JSON, each with the effects it
/// emitted. The follow-up actions of the effects are recorded like any other.
pub(crate) struct ActionHistory<F: Feature> {
    history: History<F::State, Logged>,
    /// Serializes the effects of an action.
    effects_json: fn(&[F::Effect]) -> String,
    /// The coalesce key of the last action.
    last_key: Option<String>,
    /// How many actions were recorded, including those whose place another
    /// took. Wakes whoever waits for a change.
    revision: watch::Sender<u64>,
    /// Where to leave the history if `update` panics.
    pub(crate) crash_file: Option<PathBuf>,
}

/// An action as the history stores it, taken before it is applied.
pub(crate) struct Recorded {
    action: serde_json::Result<Value>,
    key: Option<String>,
}

impl Recorded {
    pub(crate) fn new<F: Feature>(action: &F::Action) -> Self {
        Self {
            action: serde_json::to_value(action),
            key: F::coalesce_key(action),
        }
    }

    pub(crate) fn action(&self) -> Option<&Value> {
        self.action.as_ref().ok()
    }
}

/// An action and the effects it emitted, as JSON. The effects stay text
/// until they are listed: a snapshot in an effect takes several times its
/// size as a [`Value`].
struct Logged {
    action: Value,
    effects: String,
    /// Bytes of JSON the action and the effects take.
    bytes: usize,
}

impl Logged {
    fn new(action: Value, effects: String) -> Self {
        let mut length = JsonLength(effects.len());
        // Writing to a counter cannot fail.
        let _ = serde_json::to_writer(&mut length, &action);
        Self {
            action,
            effects,
            bytes: length.0,
        }
    }
}

/// Counts the bytes written to it.
struct JsonLength(usize);

impl std::io::Write for JsonLength {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0 += bytes.len();
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// Applies an action stored as JSON. Its effects are discarded: they already
/// ran when the action was dispatched.
fn apply<F: Feature>(state: &mut F::State, Logged { action, .. }: &Logged) -> Result<(), String> {
    let action = serde_json::from_value(action.clone())
        .map_err(|err| format!("cannot read recorded action {action}: {err}"))?;
    let _ = F::update(state, action);
    Ok(())
}

impl<F: Feature> ActionHistory<F> {
    pub(crate) fn new(base: F::State) -> Self
    where
        F::Effect: Serialize,
    {
        Self {
            history: History::new(base, HISTORY_CAPACITY),
            effects_json: |effects| {
                serde_json::to_string(effects).unwrap_or_else(|_| "null".into())
            },
            last_key: None,
            revision: watch::Sender::new(0),
            crash_file: None,
        }
    }

    /// Leaves the history and `action`, during which `update` panicked with
    /// `message`, for the next run.
    pub(crate) fn leave_crash(&self, action: Option<&Value>, message: &str) {
        if let Some(path) = &self.crash_file {
            let record = json!({
                "history": self.to_json(),
                "panicked": { "action": action, "message": message },
            });
            crate::crash::leave(path, &record);
        }
    }

    pub(crate) fn revisions(&self) -> watch::Receiver<u64> {
        self.revision.subscribe()
    }

    /// Records an action and the `effects` it emitted, given the state
    /// `current` right after it was applied. It takes the place of the last
    /// one if both have the same coalesce key.
    pub(crate) fn record(
        &mut self,
        Recorded { action, key }: Recorded,
        effects: &[F::Effect],
        current: &F::State,
    ) {
        self.revision.send_modify(|revision| *revision += 1);
        let coalesces = key.is_some() && key == self.last_key;
        self.last_key = key;
        let action = action.map(|action| Logged::new(action, (self.effects_json)(effects)));
        let entry = match action {
            Ok(action) if coalesces => match self.history.replace_last(action) {
                Ok(_) => None,
                Err(action) => Some(Some(action)),
            },
            action => Some(action.ok()),
        };
        if let Some(entry) = entry {
            self.history.record(entry, current, apply::<F>);
        }
        while self.history.len() > 1 && self.bytes() > HISTORY_BYTES {
            self.history.fold_oldest(current, apply::<F>);
        }
    }

    /// Bytes of JSON the listed actions and effects take.
    fn bytes(&self) -> usize {
        self.history.entries().map(|(_, logged)| logged.bytes).sum()
    }

    /// `{"base": state, "dropped": n, "revision": n, "entries": [{"seq": n, "action": action, "effects": [effect]}]}`.
    pub(crate) fn to_json(&self) -> Value {
        let entries: Vec<Value> = self
            .history
            .entries()
            .map(
                |(
                    seq,
                    Logged {
                        action, effects, ..
                    },
                )| {
                    let effects: Value = serde_json::from_str(effects).unwrap_or(Value::Null);
                    json!({ "seq": seq, "action": action, "effects": effects })
                },
            )
            .collect();
        json!({
            "base": serde_json::to_value(self.history.base()).unwrap_or(Value::Null),
            "dropped": self.history.first_seq(),
            "revision": *self.revision.borrow(),
            "entries": entries,
        })
    }

    /// The state right after entry `through`, or after every entry for `None`.
    pub(crate) fn replay(&self, through: Option<u64>) -> Result<F::State, String> {
        self.history
            .replay(through, apply::<F>)
            .map_err(|err| err.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use schemars::JsonSchema;
    use serde::{Deserialize, Serialize};
    use silon_core::Command;

    /// Appends each digit, so that the order of the actions shows in the
    /// state, and emits it twice.
    struct Digits;

    #[derive(Debug, Serialize, Deserialize, JsonSchema)]
    struct Push(u8);

    impl Feature for Digits {
        type State = String;
        type Action = Push;
        type Effect = u8;
        type Subscription = std::convert::Infallible;

        fn update(state: &mut String, Push(digit): Push) -> Command<u8> {
            state.push(char::from(b'0' + digit));
            Command::batch([Command::perform(digit), Command::perform(digit)])
        }
    }

    fn history_of(digits: &[u8]) -> (ActionHistory<Digits>, String) {
        let mut history = ActionHistory::new(String::new());
        let mut state = String::new();
        for &digit in digits {
            let action = Recorded::new::<Digits>(&Push(digit));
            let effects = Digits::update(&mut state, Push(digit)).into_effects();
            history.record(action, &effects, &state);
        }
        (history, state)
    }

    fn unserializable(key: Option<&str>) -> Recorded {
        Recorded {
            action: Err(serde::ser::Error::custom("not serializable")),
            key: key.map(Into::into),
        }
    }

    /// Named slots. `Set` overwrites its slot, and `Copy` reads them.
    struct Slots;

    #[derive(Debug, Serialize, Deserialize, JsonSchema)]
    enum SlotAction {
        Set(usize, u8),
        Copy,
    }
    use SlotAction::{Copy, Set};

    impl Feature for Slots {
        type State = ([u8; 2], Vec<[u8; 2]>);
        type Action = SlotAction;
        type Effect = ();
        type Subscription = std::convert::Infallible;

        fn update((slots, copies): &mut Self::State, action: SlotAction) -> Command<()> {
            match action {
                Set(slot, value) => slots[slot] = value,
                Copy => copies.push(*slots),
            }
            Command::none()
        }

        fn coalesce_key(action: &SlotAction) -> Option<String> {
            match action {
                Set(slot, _) => Some(format!("slot {slot}")),
                Copy => None,
            }
        }
    }

    /// Emits a copy of its state, which grows by a mebibyte per action.
    struct Snapshots;

    #[derive(Debug, Serialize, Deserialize, JsonSchema)]
    struct Grow;

    impl Feature for Snapshots {
        type State = usize;
        type Action = Grow;
        type Effect = String;
        type Subscription = std::convert::Infallible;

        fn update(size: &mut usize, Grow: Grow) -> Command<String> {
            *size += 1;
            Command::perform("x".repeat(1 << 20))
        }
    }

    #[test]
    fn large_effects_keep_the_history_within_its_byte_budget() {
        let mut history = ActionHistory::<Snapshots>::new(0);
        let mut state = 0;
        let count = 2 * HISTORY_BYTES / (1 << 20);
        for _ in 0..count {
            let effects = Snapshots::update(&mut state, Grow).into_effects();
            history.record(Recorded::new::<Snapshots>(&Grow), &effects, &state);
        }

        let json = history.to_json();
        let listed = json["entries"].as_array().unwrap().len();
        assert!(listed > 0, "{listed}");
        let bytes = serde_json::to_string(&json["entries"]).unwrap().len();
        assert!(bytes <= HISTORY_BYTES, "{bytes} bytes in {listed} entries");
        assert_eq!(json["dropped"], json!(count - listed));
        assert_eq!(history.replay(None), Ok(state));
    }

    /// Keeps the length of the text pasted last.
    struct Paste;

    #[derive(Debug, Serialize, Deserialize, JsonSchema)]
    struct Text(String);

    impl Feature for Paste {
        type State = usize;
        type Action = Text;
        type Effect = ();
        type Subscription = std::convert::Infallible;

        fn update(length: &mut usize, Text(text): Text) -> Command<()> {
            *length = text.len();
            Command::none()
        }
    }

    #[test]
    fn large_actions_count_towards_the_budget() {
        let mut history = ActionHistory::<Paste>::new(0);
        let mut state = 0;
        for _ in 0..2 * HISTORY_BYTES / (1 << 20) {
            let text = Text("x".repeat(1 << 20));
            let recorded = Recorded::new::<Paste>(&text);
            let _ = Paste::update(&mut state, text);
            history.record(recorded, &[], &state);
        }

        // Each entry is the quoted text and `[]`.
        let fit = HISTORY_BYTES / ((1 << 20) + 2 + 2);
        assert_eq!(history.to_json()["entries"].as_array().unwrap().len(), fit);
        assert_eq!(history.replay(None), Ok(state));
    }

    #[test]
    fn entries_that_take_exactly_the_budget_are_all_listed() {
        let mut history = ActionHistory::<Digits>::new(String::new());
        // `1` and `[0,0,…]` with n zeros take 1 + 2n + 1 bytes.
        let effects = vec![0; HISTORY_BYTES / 4 - 1];
        history.record(
            Recorded::new::<Digits>(&Push(1)),
            &effects,
            &"1".to_string(),
        );
        history.record(
            Recorded::new::<Digits>(&Push(2)),
            &effects,
            &"12".to_string(),
        );

        assert_eq!(history.to_json()["dropped"], json!(0));
        assert_eq!(history.replay(Some(0)), Ok("1".to_string()));
    }

    #[test]
    fn an_entry_larger_than_the_budget_is_still_listed() {
        let mut history = ActionHistory::<Digits>::new(String::new());
        let effects = vec![0; HISTORY_BYTES];
        history.record(
            Recorded::new::<Digits>(&Push(1)),
            &effects,
            &"1".to_string(),
        );

        assert_eq!(history.to_json()["entries"][0]["action"], json!(1));
        assert_eq!(history.replay(None), Ok("1".to_string()));
    }

    #[test]
    fn a_run_of_actions_with_the_same_key_keeps_the_last() {
        let mut history = ActionHistory::<Slots>::new(Default::default());
        let mut state = Default::default();
        let mut states = Vec::new();
        for action in [
            Set(0, 1),
            Set(0, 2),
            Set(1, 3),
            Set(0, 4),
            Copy,
            Copy,
            Set(0, 5),
            Set(0, 6),
            Set(0, 7),
        ] {
            let recorded = Recorded::new::<Slots>(&action);
            let _ = Slots::update(&mut state, action);
            history.record(recorded, &[], &state);
            states.push(state.clone());
        }

        let json = history.to_json();
        let listed: Vec<&Value> = json["entries"]
            .as_array()
            .unwrap()
            .iter()
            .map(|entry| &entry["action"])
            .collect();
        assert_eq!(
            listed,
            [
                &json!({ "Set": [0, 2] }),
                &json!({ "Set": [1, 3] }),
                &json!({ "Set": [0, 4] }),
                &json!("Copy"),
                &json!("Copy"),
                &json!({ "Set": [0, 7] }),
            ]
        );
        // Each entry still replays to the state after the action it lists.
        for (seq, after) in [1, 2, 3, 4, 5, 8].into_iter().enumerate() {
            assert_eq!(history.replay(Some(seq as u64)), Ok(states[after].clone()));
        }
        assert_eq!(history.replay(None), Ok(state));
    }

    #[test]
    fn a_run_goes_on_after_a_restart_in_a_new_entry() {
        let mut history = ActionHistory::<Slots>::new(Default::default());
        let state = |value| ([value, 0], Vec::new());
        history.record(Recorded::new::<Slots>(&Set(0, 1)), &[], &state(1));
        history.record(unserializable(Some("slot 0")), &[], &state(2));
        history.record(Recorded::new::<Slots>(&Set(0, 3)), &[], &state(3));

        assert_eq!(
            history.to_json()["entries"],
            json!([{ "seq": 2, "action": { "Set": [0, 3] }, "effects": [] }])
        );
        assert_eq!(history.replay(None), Ok(state(3)));
    }

    #[test]
    fn lists_actions_as_json_with_their_seq() {
        let (history, state) = history_of(&[1, 2]);

        assert_eq!(
            history.to_json(),
            json!({
                "base": "",
                "dropped": 0,
                "revision": 2,
                "entries": [
                    { "seq": 0, "action": 1, "effects": [1, 1] },
                    { "seq": 1, "action": 2, "effects": [2, 2] },
                ],
            })
        );
        assert_eq!(history.replay(None), Ok(state));
        assert_eq!(history.replay(Some(0)), Ok("1".to_string()));
        assert_eq!(
            history.replay(Some(2)),
            Err("entry 2 has not been recorded".to_string())
        );
    }

    #[test]
    fn an_unserializable_action_restarts_the_history_at_the_current_state() {
        let (mut history, _) = history_of(&[1, 2]);

        history.record(unserializable(None), &[9], &"129".to_string());

        assert_eq!(
            history.to_json(),
            json!({ "base": "129", "dropped": 3, "revision": 3, "entries": [] })
        );
    }

    #[test]
    fn an_action_that_does_not_deserialize_fails_the_replay() {
        let mut history = ActionHistory::<Digits>::new(String::new());
        let action = Recorded {
            action: Ok(json!("not a digit")),
            key: None,
        };
        history.record(action, &[], &"?".to_string());

        let err = history.replay(None).unwrap_err();
        assert!(
            err.starts_with(r#"cannot read recorded action "not a digit""#),
            "{err}"
        );
    }
}

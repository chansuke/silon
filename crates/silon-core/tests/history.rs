//! Property tests for `History` over longer runs than the Kani harness covers.

use proptest::prelude::*;
use silon_core::{History, ReplayError};

/// Order-sensitive, so a replay in the wrong order shows.
fn apply(state: &mut u64, entry: &u8) -> Result<(), String> {
    *state = state.wrapping_mul(31).wrapping_add(u64::from(*entry));
    Ok(())
}

proptest! {
    /// Each step is an action, stored or not (`None`). Replaying through any
    /// listed seq gives the state right after that action.
    #[test]
    fn replay_matches_the_states_that_were_recorded(
        capacity in 0_usize..8,
        base in any::<u64>(),
        steps in prop::collection::vec((any::<u8>(), prop::bool::weighted(0.9)), 0..40),
    ) {
        let mut history = History::new(base, capacity);
        let mut states = vec![base];
        let mut state = base;
        for &(entry, storable) in &steps {
            apply(&mut state, &entry).unwrap();
            history.record(storable.then_some(entry), &state, apply);
            states.push(state);
        }

        let count = steps.len() as u64;
        let listed = history.entries().count();
        prop_assert!(listed <= capacity);
        prop_assert_eq!(history.first_seq() + listed as u64, count);
        prop_assert_eq!(history.replay(None, apply), Ok(state));
        for seq in 0..count + 2 {
            let replayed = history.replay(Some(seq), apply);
            if seq < history.first_seq() {
                let oldest = history.first_seq();
                prop_assert_eq!(replayed, Err(ReplayError::Dropped { seq, oldest }));
            } else if seq >= count {
                prop_assert_eq!(replayed, Err(ReplayError::NotRecorded { seq }));
            } else {
                prop_assert_eq!(replayed, Ok(states[seq as usize + 1]));
            }
        }
        for (seq, entry) in history.entries() {
            prop_assert_eq!(Some(*entry), steps.get(seq as usize).map(|step| step.0));
        }
    }

    /// Each entry overwrites one slot. Replacing the last entry when the
    /// next one overwrites the same slot still replays to the final state.
    #[test]
    fn replacing_overwritten_entries_keeps_the_final_state(
        capacity in 0_usize..8,
        steps in prop::collection::vec((0_usize..3, any::<u8>()), 0..40),
    ) {
        let set = |slots: &mut [u8; 3], &(slot, value): &(usize, u8)| {
            slots[slot] = value;
            Ok(())
        };
        let mut history = History::new([0; 3], capacity);
        let mut slots = [0; 3];
        let mut last = None;
        for &step in &steps {
            set(&mut slots, &step).unwrap();
            if last != Some(step.0) || history.replace_last(step).is_err() {
                history.record(Some(step), &slots, set);
            }
            last = Some(step.0);
            prop_assert_eq!(history.replay(None, set), Ok(slots));
        }
        prop_assert!(history.entries().count() <= capacity);
    }

    /// Folding the oldest entries at any point keeps every listed entry
    /// replaying to the state right after it.
    #[test]
    fn folding_the_oldest_keeps_the_replay(
        base in any::<u64>(),
        steps in prop::collection::vec((any::<u8>(), 0_usize..3), 0..40),
    ) {
        let mut history = History::new(base, 8);
        let mut states = vec![base];
        let mut state = base;
        for &(entry, folds) in &steps {
            apply(&mut state, &entry).unwrap();
            history.record(Some(entry), &state, apply);
            states.push(state);
            for _ in 0..folds {
                let first = history.first_seq();
                let listed = history.len();
                prop_assert!(history.fold_oldest(&state, apply));
                prop_assert_eq!(history.len(), listed.saturating_sub(1));
                prop_assert_eq!(history.first_seq(), first + u64::from(listed > 0));
            }
            prop_assert_eq!(history.is_empty(), history.entries().next().is_none());
            prop_assert_eq!(history.base(), &states[history.first_seq() as usize]);
            prop_assert_eq!(history.replay(None, apply), Ok(state));
        }
    }
}

#[test]
fn replacing_the_last_entry_gives_back_the_one_it_replaced() {
    let mut history = History::new(0, 4);
    assert_eq!(history.replace_last(1), Err(1));
    history.record(Some(1), &1, apply);
    assert_eq!(history.replace_last(2), Ok(1));
    assert_eq!(history.entries().collect::<Vec<_>>(), [(0, &2)]);
}

#[test]
fn an_oldest_entry_that_cannot_be_applied_restarts_at_the_current_state() {
    let mut history = History::new(0_u64, 4);
    history.record(Some(1_u8), &1, apply);
    history.record(Some(2), &33, apply);

    assert!(!history.fold_oldest(&33, |_, _| Err("broken".into())));

    assert_eq!(
        (history.base(), history.len(), history.first_seq()),
        (&33, 0, 2)
    );
}

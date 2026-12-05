use serde_json::json;
use silon_core::TestHarness;

use super::*;

type Harness = TestHarness<Inspector>;

fn get(path: &str) -> Request {
    Request::Get(path.into())
}

fn entry(seq: u64, action: Value) -> Entry {
    Entry {
        seq,
        action,
        effects: None,
    }
}

fn history(base: Value, first: u64, actions: &[Value]) -> Value {
    let entries: Vec<Value> = (first..)
        .zip(actions)
        .map(|(seq, action)| json!({ "seq": seq, "action": action }))
        .collect();
    let revision = first + actions.len() as u64;
    json!({ "base": base, "dropped": first, "revision": revision, "entries": entries })
}

/// Takes the effects and returns the requests among them with their ids,
/// except for one that asks for a crash. Each must come with its time limit.
fn calls(h: &mut Harness) -> Vec<(u64, Request)> {
    let mut calls = all_calls(h);
    calls.retain(
        |(_, request)| !matches!(request, Request::Get(path) if path.starts_with("/crash/")),
    );
    calls
}

/// Takes the effects and returns all requests among them with their ids.
fn all_calls(h: &mut Harness) -> Vec<(u64, Request)> {
    let effects = h.take_effects();
    effects
        .iter()
        .filter_map(|effect| match effect {
            InspectorEffect::Call { id, addr, request } => {
                assert_eq!(addr, "app:1");
                let waits = matches!(request, Request::Get(path) if path.contains("?after="));
                let limit = InspectorEffect::Wait {
                    id: *id,
                    delay: if waits { CHANGE_TIMEOUT } else { TIMEOUT },
                };
                assert!(effects.contains(&limit), "{request:?} has no time limit");
                Some((*id, request.clone()))
            }
            _ => None,
        })
        .collect()
}

/// Takes the effects, which must hold exactly one request, for `request`.
fn call(h: &mut Harness, request: Request) -> u64 {
    let calls = calls(h);
    assert_eq!(calls.len(), 1, "{calls:?}");
    assert_eq!(calls[0].1, request);
    calls[0].0
}

fn answer(h: &mut Harness, id: u64, answer: Value) {
    h.send(InspectorAction::Answered {
        id,
        result: Ok(answer),
    });
}

fn fail(h: &mut Harness, id: u64, failure: Failure) {
    h.send(InspectorAction::Answered {
        id,
        result: Err(failure),
    });
}

/// Ends the wait under way and returns the request for a change after
/// `revision` that follows.
fn follow(h: &mut Harness, revision: u64) -> u64 {
    let id = pause(h);
    h.take_effects();
    h.send(InspectorAction::Elapsed { id });
    call(h, get(&format!("/history/one?after={revision}")))
}

/// The wait before the next poll.
fn pause(h: &Harness) -> u64 {
    let mut pauses = h
        .state
        .pending
        .iter()
        .filter(|(_, purpose)| **purpose == Purpose::Pause);
    let (id, _) = pauses.next().expect("no wait");
    assert_eq!(pauses.next(), None, "two waits would poll twice as often");
    *id
}

fn features(names: &[&str]) -> Value {
    names
        .iter()
        .map(|name| json!({ "name": name, "schema": { "enum": ["Go", name] } }))
        .collect()
}

/// An inspector that has just asked `app` for the history of `one`.
fn asking() -> (Harness, u64) {
    let mut h = Harness::new(InspectorState::new("app:1".into()));
    h.send(InspectorAction::Start);
    let id = call(&mut h, get("/features"));
    answer(&mut h, id, features(&["one", "two/2"]));
    let id = call(&mut h, get("/history/one"));
    (h, id)
}

/// An inspector that shows actions 4 to 6, the last of them loaded.
fn showing() -> Harness {
    let (mut h, id) = asking();
    let actions = [json!("Go"), json!({ "Add": 2 }), json!({ "Add": 3 })];
    answer(&mut h, id, history(json!(10), 4, &actions));
    settle(&mut h, 5, 6);
    h
}

/// Answers the requests for the states after actions `before` and `after`
/// with ten times those numbers.
fn settle(h: &mut Harness, before: u64, after: u64) {
    let calls = calls(h);
    let expected = [before, after].map(|seq| Request::Get(format!("/replay/one?through={seq}")));
    let requests: Vec<_> = calls.iter().map(|(_, request)| request.clone()).collect();
    assert_eq!(requests, expected);
    for ((id, _), seq) in calls.into_iter().zip([before, after]) {
        answer(
            h,
            id,
            json!({ "state": seq * 10, "matches_current": false }),
        );
    }
}

fn shown(h: &Harness) -> Option<(u64, Option<Value>, Option<Value>)> {
    let moment = h.state.moment.clone()?;
    Some((moment.entry.seq, moment.before, moment.after))
}

#[test]
fn connecting_shows_the_first_feature_and_then_waits_for_changes() {
    let (mut h, id) = asking();
    assert_eq!(h.state.link, Link::Online);
    assert_eq!(h.state.feature.as_deref(), Some("one"));
    assert_eq!(h.state.examples(), [json!("Go"), json!("one")]);

    answer(&mut h, id, history(json!(0), 0, &[]));
    let id = pause(&h);
    let crash = id - 1;
    assert_eq!(
        h.take_effects(),
        [
            InspectorEffect::Call {
                id: crash,
                addr: "app:1".into(),
                request: get("/crash/one"),
            },
            InspectorEffect::Wait {
                id: crash,
                delay: TIMEOUT,
            },
            InspectorEffect::Wait { id, delay: GAP },
        ],
        "the run may follow one that panicked"
    );
    assert_eq!(h.state.moment, None);

    h.send(InspectorAction::Elapsed { id });
    call(&mut h, get("/history/one?after=0"));
    h.send(InspectorAction::Elapsed { id });
    assert!(h.take_effects().is_empty(), "a wait counts once");
}

#[test]
fn the_newest_action_is_shown_once_both_states_are_there() {
    let (mut h, id) = asking();
    answer(
        &mut h,
        id,
        history(json!(0), 4, &[json!("Go"), json!("Stop")]),
    );

    let calls = calls(&mut h);
    let [(before, _), (after, _)] = calls[..] else {
        panic!("{calls:?}")
    };
    answer(&mut h, after, json!({ "state": 2 }));
    assert_eq!(shown(&h), None);
    answer(&mut h, before, json!({ "state": 1 }));
    assert_eq!(shown(&h), Some((5, Some(json!(1)), Some(json!(2)))));
    assert_eq!(h.state.loading, None);
}

#[test]
fn the_first_action_starts_from_the_base() {
    let mut h = showing();
    h.send(InspectorAction::Select(4));
    let id = call(&mut h, get("/replay/one?through=4"));
    assert_eq!(shown(&h).unwrap().0, 6, "the old one stays until then");

    answer(&mut h, id, json!({ "state": 40 }));
    assert_eq!(shown(&h), Some((4, Some(json!(10)), Some(json!(40)))));
}

#[test]
fn late_answers_for_another_action_are_ignored() {
    let mut h = showing();
    h.send(InspectorAction::Select(5));
    let late = calls(&mut h);
    h.send(InspectorAction::Select(4));
    let id = call(&mut h, get("/replay/one?through=4"));

    for (late, _) in late {
        answer(&mut h, late, json!({ "state": "late" }));
    }
    assert_eq!(shown(&h).unwrap().0, 6);
    answer(&mut h, id, json!({ "state": 40 }));
    assert_eq!(shown(&h), Some((4, Some(json!(10)), Some(json!(40)))));

    h.send(InspectorAction::Select(99));
    assert_eq!(h.state.selection, Selection::At(4), "no such action");
}

#[test]
fn returning_to_the_shown_action_stops_loading_the_other() {
    let mut h = showing();
    h.send(InspectorAction::Select(5));
    let late = calls(&mut h);
    h.send(InspectorAction::Select(5));
    assert!(h.take_effects().is_empty(), "it is loading already");

    h.send(InspectorAction::Follow);
    assert!(h.take_effects().is_empty(), "action 6 is still shown");
    for (late, _) in late {
        answer(&mut h, late, json!({ "state": "late" }));
    }
    assert_eq!(shown(&h), Some((6, Some(json!(50)), Some(json!(60)))));
    assert_eq!(h.state.loading, None);
}

fn poll(h: &mut Harness, answered: Value) {
    let revision = h.state.timeline.as_ref().unwrap().revision;
    let id = follow(h, revision);
    answer(h, id, answered);
}

#[test]
fn live_follows_new_actions_and_a_selection_stays() {
    let actions = [json!("Go"), json!({ "Add": 2 }), json!({ "Add": 3 })];
    let more = [&actions[..], &[json!("Stop")]].concat();

    let mut h = showing();
    poll(&mut h, history(json!(10), 4, &actions));
    assert!(calls(&mut h).is_empty(), "nothing is new");
    poll(&mut h, history(json!(10), 4, &more));
    settle(&mut h, 6, 7);
    assert_eq!(shown(&h).unwrap().0, 7);

    let mut h = showing();
    h.send(InspectorAction::Select(6));
    poll(&mut h, history(json!(10), 4, &more));
    assert!(calls(&mut h).is_empty());
    assert_eq!(h.state.selected().unwrap().seq, 6);
}

#[test]
fn an_action_that_was_coalesced_is_loaded_again() {
    let mut h = showing();
    let actions = [json!("Go"), json!({ "Add": 2 }), json!({ "Add": 9 })];
    let mut coalesced = history(json!(10), 4, &actions);
    coalesced["revision"] = json!(8);
    poll(&mut h, coalesced);
    settle(&mut h, 5, 6);
    follow(&mut h, 8);

    let moment = h.state.moment.as_ref().unwrap();
    assert_eq!(moment.entry, entry(6, json!({ "Add": 9 })));
}

#[test]
fn a_selection_that_is_gone_goes_back_to_live() {
    let mut h = showing();
    h.send(InspectorAction::Select(4));
    poll(&mut h, history(json!(40), 5, &[json!("Go"), json!("Go")]));
    assert_eq!(h.state.selection, Selection::Live, "dropped");

    // After a restart, action 5 is another one.
    let mut h = showing();
    h.send(InspectorAction::Select(5));
    poll(&mut h, history(json!(0), 0, &vec![json!("Go"); 6]));
    assert_eq!(h.state.selection, Selection::Live, "restarted");
}

#[test]
fn a_restarted_app_starts_over_however_much_it_has_recorded() {
    let go = |count| vec![json!("Go"); count];
    let restarts = [
        history(json!(0), 0, &[]),
        history(json!(0), 0, &go(6)),
        // As many or more, but action 5 is not the one it was.
        history(json!(0), 0, &go(7)),
        history(json!(0), 0, &go(20)),
    ];
    for restarted in restarts {
        let mut h = showing();
        h.send(InspectorAction::Select(6));
        poll(&mut h, restarted);
        assert_eq!(h.state.selection, Selection::Live);
        assert_eq!(shown(&h), None, "it is from before the restart");
    }

    // The same actions, but fewer than the app had coalesced into them.
    let actions = [json!("Go"), json!({ "Add": 2 }), json!({ "Add": 3 })];
    let mut h = showing();
    let mut restarted = history(json!(0), 4, &actions);
    restarted["revision"] = json!(6);
    poll(&mut h, restarted);
    assert_eq!(shown(&h), None);

    // Fewer actions, though more than before coalesced into them.
    let mut h = showing();
    let mut restarted = history(json!(0), 0, &go(2));
    restarted["revision"] = json!(50);
    poll(&mut h, restarted);
    assert_eq!(shown(&h).map(|(seq, ..)| seq), None);

    // Older actions that are no longer listed are no sign of a restart.
    let mut h = showing();
    h.send(InspectorAction::Select(6));
    let listed = [json!({ "Add": 2 }), json!({ "Add": 3 })];
    poll(&mut h, history(json!(40), 5, &listed));
    assert_eq!(h.state.selection, Selection::At(6));
    assert_eq!(shown(&h), Some((6, Some(json!(50)), Some(json!(60)))));

    // Only the newest action can change, when others coalesce into it.
    let actions = [json!("Go"), json!({ "Add": 2 }), json!({ "Add": 9 })];
    let mut h = showing();
    h.send(InspectorAction::Select(6));
    poll(&mut h, history(json!(10), 4, &actions));
    assert_eq!(h.state.selection, Selection::At(6));
    assert_eq!(shown(&h).unwrap().0, 6);
}

/// An inspector whose app restarted after action 6 and then did `actions`.
fn restarted(actions: &[Value]) -> Harness {
    let mut h = showing();
    poll(&mut h, history(json!(0), 0, actions));
    h.take_effects();
    h
}

#[test]
fn the_run_before_a_restart_can_be_opened_and_copied() {
    let mut h = restarted(&[json!("New")]);
    assert_eq!(visible(&h), [0], "the new run is shown first");
    assert!(h.state.opened().is_none());

    h.send(InspectorAction::OpenPrevious);
    assert_eq!(visible(&h), [4, 5, 6]);
    assert_eq!(h.state.selected().unwrap().seq, 6);
    let moment = h.state.shown_moment().unwrap();
    assert_eq!(moment.after, Some(json!(60)));
    h.send(InspectorAction::EditMoment);
    assert_eq!(h.state.draft, r#"{"Add":3}"#);
    assert!(h.take_effects().is_empty(), "nothing is left to ask for");

    h.send(InspectorAction::CopyTest);
    let actions = [
        entry(4, json!("Go")),
        entry(5, json!({ "Add": 2 })),
        entry(6, json!({ "Add": 3 })),
    ];
    let source = export::test_source("one", &json!(10), &actions, &json!(60));
    assert_eq!(h.take_effects(), [InspectorEffect::Copy(source)]);

    h.send(InspectorAction::Follow);
    assert_eq!((visible(&h), &h.state.notice), (vec![0], &None));
    assert_eq!(h.state.selected().unwrap().seq, 0);
    h.send(InspectorAction::OpenPrevious);
    assert_eq!(visible(&h), [4, 5, 6], "it can be opened again");
}

#[test]
fn only_the_loaded_action_of_the_previous_run_can_be_shown() {
    let mut h = restarted(&[json!("New")]);
    h.send(InspectorAction::OpenPrevious);
    for action in [InspectorAction::Select(4), InspectorAction::Step(-1)] {
        h.send(action);
        assert!(h.take_effects().is_empty(), "the app cannot replay it");
        assert_eq!(h.state.selected().unwrap().seq, 6);
        let notice = h.state.notice.clone().unwrap();
        assert!(notice.failed && notice.text.contains("restarted"));
    }
    h.send(InspectorAction::OpenPrevious);
    assert!(h.state.notice.is_some(), "it is open already");
    h.send(InspectorAction::Select(6));
    assert_eq!(h.state.notice, None);

    // Action 0 is one of the new run.
    h.send(InspectorAction::Select(0));
    assert_eq!(
        (h.state.selected().unwrap().seq, &h.state.notice),
        (6, &None)
    );
}

#[test]
fn the_new_run_is_followed_while_the_previous_one_is_open() {
    let mut h = restarted(&[]);
    h.send(InspectorAction::OpenPrevious);
    poll(&mut h, history(json!(0), 0, &[json!("New")]));
    let after = call(&mut h, get("/replay/one?through=0"));
    answer(&mut h, after, json!({ "state": 1 }));
    assert_eq!(visible(&h), [4, 5, 6]);
    assert_eq!(h.state.shown_moment().unwrap().entry.seq, 6);

    h.send(InspectorAction::Follow);
    assert!(h.take_effects().is_empty(), "it has loaded already");
    assert_eq!(shown(&h), Some((0, Some(json!(0)), Some(json!(1)))));
}

#[test]
fn the_previous_run_is_the_last_one_with_actions() {
    let previous = |h: &Harness| h.state.previous.as_ref().unwrap().timeline.base.clone();
    let mut again = history(json!(5), 0, &[json!("Again")]);
    again["revision"] = json!(0);

    // The new run had no actions before it, too, restarted.
    let mut empty = history(json!(7), 0, &[]);
    empty["revision"] = json!(1);
    let mut h = showing();
    poll(&mut h, empty);
    poll(&mut h, again.clone());
    assert_eq!(previous(&h), json!(10));

    // It had one.
    let mut h = restarted(&[json!("New")]);
    poll(&mut h, again.clone());
    assert_eq!(previous(&h), json!(0));

    // It had one, but another run is being looked at.
    let mut h = restarted(&[json!("New")]);
    h.send(InspectorAction::OpenPrevious);
    poll(&mut h, again);
    assert_eq!((previous(&h), visible(&h)), (json!(10), vec![4, 5, 6]));
}

#[test]
fn the_previous_run_belongs_to_its_feature() {
    let mut h = showing();
    h.send(InspectorAction::OpenPrevious);
    assert_eq!(visible(&h), [4, 5, 6], "there is no previous run");
    assert_eq!(h.state.previous, None);

    let mut h = restarted(&[]);
    h.send(InspectorAction::OpenPrevious)
        .send(InspectorAction::SelectFeature("two/2".into()));
    assert_eq!((&h.state.previous, visible(&h)), (&None, vec![]));
}

#[test]
fn the_last_action_loaded_from_a_lost_app_stays_and_can_be_copied() {
    let mut h = showing();
    let id = follow(&mut h, 7);
    fail(&mut h, id, Failure::Unreachable("refused".into()));
    h.take_effects();

    for action in [InspectorAction::Select(4), InspectorAction::Step(-1)] {
        h.send(action);
        assert!(h.take_effects().is_empty(), "nobody would answer");
        assert_eq!(h.state.selection, Selection::Live);
        assert_eq!(shown(&h), Some((6, Some(json!(50)), Some(json!(60)))));
        let notice = h.state.notice.clone().unwrap();
        assert!(notice.failed && notice.text.contains("offline"));
    }
    // Choosing the action that is shown is fine.
    h.send(InspectorAction::Select(6));
    assert_eq!(h.state.selection, Selection::At(6));
    assert_eq!(h.state.notice, None);

    h.send(InspectorAction::CopyTest);
    let effects = h.take_effects();
    assert!(matches!(&effects[..], [InspectorEffect::Copy(test)] if test.contains("Add")));
}

#[test]
fn a_state_that_cannot_be_replayed_says_why() {
    let mut h = showing();
    h.send(InspectorAction::Select(5));
    let calls = calls(&mut h);
    fail(&mut h, calls[0].0, Failure::Refused("dropped".into()));

    let moment = h.state.moment.clone().unwrap();
    assert_eq!((moment.entry.seq, moment.before), (5, None));
    assert_eq!(moment.error.as_deref(), Some("dropped"));
    assert_eq!(h.state.link, Link::Online);

    answer(&mut h, calls[1].0, json!({ "state": 1 }));
    assert_eq!(h.state.moment.unwrap().after, None);
}

#[test]
fn a_lost_app_keeps_its_history_and_is_tried_less_and_less_often() {
    let mut h = showing();
    let mut id = follow(&mut h, 7);

    for millis in [500, 1000, 2000, 4000, 8000, 8000] {
        fail(&mut h, id, Failure::Unreachable("refused".into()));
        let retry = Duration::from_millis(millis);
        let error = "refused".to_owned();
        assert_eq!(h.state.link, Link::Offline { error, retry });
        let wait = pause(&h);
        assert_eq!(h.state.pending.len(), 1);
        assert_eq!(
            h.take_effects(),
            [InspectorEffect::Wait {
                id: wait,
                delay: retry
            }]
        );
        h.send(InspectorAction::Elapsed { id: wait });
        id = call(&mut h, get("/features"));
    }
    assert_eq!(shown(&h).unwrap().0, 6);

    answer(&mut h, id, features(&["one"]));
    assert_eq!((&h.state.link, h.state.failures), (&Link::Online, 0));
    assert_eq!(shown(&h).unwrap().0, 6);
    // Not after a revision, which the app may reach again after a restart.
    call(&mut h, get("/history/one"));
}

#[test]
fn retries_never_overflow() {
    let mut h = Harness::new(InspectorState {
        failures: u32::MAX,
        ..InspectorState::new("app:1".into())
    });
    h.send(InspectorAction::Start);
    let id = call(&mut h, get("/features"));
    fail(&mut h, id, Failure::Refused("no".into()));
    assert_eq!(h.state.failures, u32::MAX);
    assert!(matches!(h.state.link, Link::Offline { retry, .. } if retry == MAX_RETRY));
}

#[test]
fn a_request_without_an_answer_fails_in_time() {
    let (mut h, id) = asking();
    h.send(InspectorAction::Elapsed { id });
    let Link::Offline { error, .. } = &h.state.link else {
        panic!("{:?}", h.state.link)
    };
    assert_eq!(error, "no answer in time");

    h.take_effects();
    answer(&mut h, id, history(json!(0), 0, &[]));
    assert_eq!(h.state.timeline, None, "it is too late");
    assert!(h.take_effects().is_empty());
}

#[test]
fn answers_of_another_kind_of_server_lose_the_app() {
    let mut h = Harness::new(InspectorState::new("app:1".into()));
    h.send(InspectorAction::Start);
    let id = call(&mut h, get("/features"));
    answer(&mut h, id, json!({ "hello": 1 }));
    assert!(
        matches!(&h.state.link, Link::Offline { error, .. } if error.starts_with("not a Silon"))
    );

    let (mut h, id) = asking();
    answer(&mut h, id, json!([]));
    assert!(
        matches!(&h.state.link, Link::Offline { error, .. } if error.starts_with("cannot read"))
    );
}

#[test]
fn an_app_without_features_is_asked_again() {
    let mut h = Harness::new(InspectorState::new("app:1".into()));
    h.send(InspectorAction::Start);
    let id = call(&mut h, get("/features"));
    answer(&mut h, id, json!([]));
    assert_eq!((&h.state.link, &h.state.feature), (&Link::Online, &None));
    assert!(h.state.examples().is_empty());

    let id = pause(&h);
    h.send(InspectorAction::SendDraft)
        .send(InspectorAction::Elapsed { id });
    call(&mut h, get("/features"));
}

#[test]
fn another_feature_starts_over_and_ignores_the_first() {
    let mut h = showing();
    h.send(InspectorAction::Draft("1".into()));
    h.send(InspectorAction::Select(5));
    let late = calls(&mut h);
    h.send(InspectorAction::SendDraft);
    let dispatched = calls(&mut h)[0].0;

    h.send(InspectorAction::SelectFeature("two/2".into()));
    let id = call(&mut h, get("/history/two%2F2"));
    assert_eq!((&h.state.timeline, shown(&h)), (&None, None));
    assert_eq!((h.state.draft.as_str(), &h.state.notice), ("", &None));
    assert_eq!(h.state.selection, Selection::Live);
    assert_eq!(h.state.pending.keys().collect::<Vec<_>>(), [&id]);
    for (late, _) in late {
        answer(&mut h, late, json!({ "state": "late" }));
    }
    answer(&mut h, dispatched, json!(1));
    assert_eq!((shown(&h), &h.state.notice), (None, &None));

    h.take_effects();
    h.send(InspectorAction::SelectFeature("two/2".into()))
        .send(InspectorAction::SelectFeature("three".into()));
    assert!(h.take_effects().is_empty(), "shown already, and unknown");
    assert_eq!(h.state.feature.as_deref(), Some("two/2"));
}

#[test]
fn switching_the_feature_of_a_lost_app_leaves_the_retry_alone() {
    let (mut h, id) = asking();
    fail(&mut h, id, Failure::Unreachable("refused".into()));
    let wait = pause(&h);
    h.take_effects();

    h.send(InspectorAction::SelectFeature("two/2".into()));
    assert!(h.take_effects().is_empty());
    assert_eq!(pause(&h), wait);
}

#[test]
fn a_reconnected_app_without_the_feature_shows_its_first() {
    let mut h = showing();
    let id = follow(&mut h, 7);
    fail(&mut h, id, Failure::Refused("unknown feature `one`".into()));
    let wait = pause(&h);
    h.take_effects();
    h.send(InspectorAction::Elapsed { id: wait });
    let id = call(&mut h, get("/features"));
    answer(&mut h, id, features(&["other"]));

    assert_eq!(h.state.feature.as_deref(), Some("other"));
    assert_eq!((&h.state.timeline, shown(&h)), (&None, None));
    call(&mut h, get("/history/other"));
}

fn visible(h: &Harness) -> Vec<u64> {
    h.state.visible().iter().map(|entry| entry.seq).collect()
}

#[test]
fn the_filter_takes_and_leaves_out_words_of_the_name() {
    let mut h = showing();
    for (filter, expected) in [
        ("", vec![4, 5, 6]),
        ("  ", vec![4, 5, 6]),
        ("ADD", vec![5, 6]),
        ("-add", vec![4]),
        ("-", vec![4, 5, 6]),
        ("a d", vec![5, 6]),
        ("a -d", vec![]),
        ("3", vec![]),
    ] {
        h.send(InspectorAction::Filter(filter.into()));
        assert_eq!(visible(&h), expected, "{filter:?}");
    }
}

#[test]
fn steps_move_through_the_listed_actions_and_stop_at_the_ends() {
    let mut h = showing();
    let mut step = |by, expected| {
        h.send(InspectorAction::Step(by));
        assert_eq!(h.state.selection, Selection::At(expected));
    };
    step(-1, 5);
    step(-9, 4);
    step(1, 5);
    step(i32::MAX, 6);
    step(i32::MIN, 4);

    // From a hidden action, to its nearest listed neighbours.
    h.send(InspectorAction::Filter("add".into()))
        .send(InspectorAction::Select(4))
        .send(InspectorAction::Step(1));
    assert_eq!(h.state.selection, Selection::At(5));
    h.send(InspectorAction::Filter("go".into()))
        .send(InspectorAction::Select(6))
        .send(InspectorAction::Step(-1));
    assert_eq!(h.state.selection, Selection::At(4));
    h.send(InspectorAction::Filter("nothing".into()))
        .send(InspectorAction::Step(-1));
    assert_eq!(h.state.selection, Selection::At(4));
}

#[test]
fn a_sent_draft_leaves_its_result_to_the_request_under_way() {
    let mut h = showing();
    let waiting = follow(&mut h, 7);
    h.send(InspectorAction::Draft(r#"{"Add": 1}"#.into()))
        .send(InspectorAction::SendDraft);
    let request = Request::Post("/dispatch/one".into(), json!({ "Add": 1 }));
    let id = call(&mut h, request);

    answer(&mut h, id, json!(1));
    assert!(h.take_effects().is_empty());
    assert_eq!(h.state.pending.get(&waiting), Some(&Purpose::History));
    let notice = h.state.notice.clone().unwrap();
    assert_eq!((notice.text.as_str(), notice.failed), ("Sent.", false));

    h.send(InspectorAction::Select(4));
    assert_eq!(h.state.notice, None);
}

#[test]
fn a_bad_draft_says_why() {
    let mut h = showing();
    h.send(InspectorAction::Draft("{".into()))
        .send(InspectorAction::SendDraft);
    assert!(calls(&mut h).is_empty());
    let notice = h.state.notice.clone().unwrap();
    assert!(notice.failed && notice.text.starts_with("not valid JSON"));

    h.send(InspectorAction::Draft("1".into()));
    assert_eq!(h.state.notice, None);
    h.send(InspectorAction::SendDraft);
    let id = calls(&mut h)[0].0;
    fail(&mut h, id, Failure::Refused("invalid action".into()));
    let notice = h.state.notice.clone().unwrap();
    assert_eq!(
        (notice.text.as_str(), notice.failed),
        ("invalid action", true)
    );
    assert_eq!(h.state.link, Link::Online);
}

#[test]
fn the_shown_action_can_be_edited() {
    let mut h = showing();
    h.send(InspectorAction::EditMoment);
    assert_eq!(h.state.draft, r#"{"Add":3}"#);

    let (mut h, _) = asking();
    h.send(InspectorAction::EditMoment);
    assert_eq!(h.state.draft, "");
}

#[test]
fn the_copied_test_ends_at_the_shown_action() {
    let mut h = showing();
    h.send(InspectorAction::Select(5));
    settle(&mut h, 4, 5);
    h.send(InspectorAction::CopyTest);

    let actions = [entry(4, json!("Go")), entry(5, json!({ "Add": 2 }))];
    let source = export::test_source("one", &json!(10), &actions, &json!(50));
    assert_eq!(h.take_effects(), [InspectorEffect::Copy(source)]);
    assert!(!h.state.notice.as_ref().unwrap().failed);

    let (mut h, _) = asking();
    h.send(InspectorAction::CopyTest);
    assert!(h.take_effects().is_empty());
    assert!(h.state.notice.unwrap().failed);
}

#[test]
fn actions_have_names_and_payloads() {
    let parts = |action: Value| {
        let name = action_name(&action).to_owned();
        (name, action_payload(&action).cloned())
    };
    assert_eq!(parts(json!("Go")), ("Go".into(), None));
    assert_eq!(parts(json!({ "Add": 2 })), ("Add".into(), Some(json!(2))));
    let other = json!({ "a": 1, "b": 2 });
    assert_eq!(parts(other.clone()), ("(action)".into(), Some(other)));
}

#[test]
fn previews_are_cut_between_characters() {
    assert_eq!(preview(&json!([1, 2]), 5), "[1,2]");
    assert_eq!(preview(&json!([1, 2]), 4), "[1,2…");
    assert_eq!(preview(&json!("日本"), 8), "\"日本\"");
    assert_eq!(preview(&json!("日本"), 6), "\"日…");
    assert_eq!(preview(&json!(1), 0), "…");
}

/// What app `one` left when `Add 4` panicked after `actions` from 0.
fn crash(actions: &[Value]) -> Value {
    json!({
        "history": history(json!(0), 0, actions),
        "panicked": { "action": { "Add": 4 }, "message": "too many" },
    })
}

/// Answers the request for a crash with `answer`.
fn answer_crash(h: &mut Harness, answered: Value) {
    let crashes: Vec<_> = all_calls(h)
        .into_iter()
        .filter(|(_, request)| *request == get("/crash/one"))
        .collect();
    assert_eq!(crashes.len(), 1, "{crashes:?}");
    answer(h, crashes[0].0, answered);
}

fn panicked() -> Option<Panicked> {
    Some(Panicked {
        action: Some(json!({ "Add": 4 })),
        message: "too many".into(),
    })
}

#[test]
fn a_panic_in_the_run_before_the_inspector_started_can_be_opened() {
    let (mut h, id) = asking();
    answer(&mut h, id, history(json!(0), 0, &[]));
    answer_crash(&mut h, crash(&[json!("Go"), json!("Go")]));
    let previous = h.state.previous.clone().unwrap();
    assert_eq!((previous.open, previous.panicked), (false, panicked()));

    h.send(InspectorAction::OpenPrevious);
    assert_eq!(visible(&h), [0, 1]);
    assert_eq!(h.state.shown_moment(), None, "its states are gone");

    // A panic in the first action leaves no actions, but is still shown.
    let (mut h, id) = asking();
    answer(&mut h, id, history(json!(0), 0, &[]));
    answer_crash(&mut h, crash(&[]));
    assert_eq!(h.state.previous.clone().unwrap().panicked, panicked());
}

#[test]
fn a_run_without_a_panic_or_an_older_app_shows_nothing_more() {
    let (mut h, id) = asking();
    answer(&mut h, id, history(json!(0), 0, &[]));
    answer_crash(&mut h, Value::Null);
    assert_eq!(h.state.previous, None);

    let (mut h, id) = asking();
    answer(&mut h, id, history(json!(0), 0, &[]));
    let crashes = all_calls(&mut h);
    fail(
        &mut h,
        crashes[0].0,
        Failure::Refused("404 Not Found".into()),
    );
    assert_eq!((&h.state.previous, &h.state.link), (&None, &Link::Online));
}

#[test]
fn a_panic_after_the_actions_seen_completes_that_run() {
    let mut h = showing();
    poll(&mut h, history(json!(0), 0, &[]));
    let actions = [
        json!("Go"),
        json!({ "Add": 2 }),
        json!({ "Add": 3 }),
        json!("Go"),
    ];
    let mut left = crash(&[]);
    left["history"] = history(json!(10), 4, &actions);
    answer_crash(&mut h, left);

    let previous = h.state.previous.clone().unwrap();
    assert_eq!(previous.panicked, panicked());
    let seqs: Vec<u64> = previous.timeline.entries.iter().map(|e| e.seq).collect();
    assert_eq!(seqs, [4, 5, 6, 7], "the crash has the newer history");
    assert_eq!(
        previous.moment.unwrap().after,
        Some(json!(60)),
        "the loaded moment stays"
    );
}

#[test]
fn a_panic_of_another_run_replaces_the_previous_one_unless_it_is_open() {
    let mut h = showing();
    poll(&mut h, history(json!(0), 0, &[]));
    answer_crash(&mut h, crash(&[json!("Other")]));
    let previous = h.state.previous.clone().unwrap();
    assert_eq!(
        (previous.timeline.base, previous.panicked),
        (json!(0), panicked())
    );

    let mut h = showing();
    poll(&mut h, history(json!(0), 0, &[]));
    h.send(InspectorAction::OpenPrevious);
    answer_crash(&mut h, crash(&[json!("Other")]));
    let previous = h.state.previous.clone().unwrap();
    assert_eq!(
        (previous.timeline.base, previous.panicked),
        (json!(10), None)
    );
}

#[test]
fn a_crash_is_asked_for_once_per_run() {
    let mut h = showing();
    poll(
        &mut h,
        history(
            json!(10),
            4,
            &[
                json!("Go"),
                json!({ "Add": 2 }),
                json!({ "Add": 3 }),
                json!("Go"),
            ],
        ),
    );
    let crashes = all_calls(&mut h)
        .into_iter()
        .filter(|(_, request)| *request == get("/crash/one"))
        .count();
    assert_eq!(crashes, 0, "the same run");

    // Another feature forgets the crash of the first.
    let (mut h, id) = asking();
    answer(&mut h, id, history(json!(0), 0, &[]));
    let crashes = all_calls(&mut h);
    h.send(InspectorAction::SelectFeature("two/2".into()));
    answer(&mut h, crashes[0].0, crash(&[json!("Go")]));
    assert_eq!(h.state.previous, None);
}

#[test]
fn an_app_from_before_revisions_is_asked_twice_a_second() {
    // Silon 0.1.0 lists no revision and answers `after` at once.
    let old = |actions: &[Value]| {
        let mut history = history(json!(0), 0, actions);
        history.as_object_mut().unwrap().remove("revision");
        history
    };
    let (mut h, id) = asking();
    answer(&mut h, id, old(&[json!("Go")]));
    assert_eq!(h.state.link, Link::Online);
    let after = call(&mut h, get("/replay/one?through=0"));
    answer(&mut h, after, json!({ "state": 1 }));
    assert_eq!(shown(&h), Some((0, Some(json!(0)), Some(json!(1)))));

    let id = follow(&mut h, 0);
    answer(&mut h, id, old(&[json!("Go"), json!("Go")]));
    assert_eq!(
        pause_delay(&mut h),
        GAP,
        "it answers at once, so wait between asks"
    );
    assert_eq!(visible(&h), [0, 1]);
    assert_eq!(h.state.previous, None, "the same run");
}

/// Takes the effects and returns the delay of the wait before the next poll.
fn pause_delay(h: &mut Harness) -> Duration {
    let id = pause(h);
    let effects = h.take_effects();
    effects
        .iter()
        .find_map(|effect| match effect {
            InspectorEffect::Wait { id: wait, delay } if *wait == id => Some(*delay),
            _ => None,
        })
        .expect("no wait")
}

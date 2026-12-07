use silon_core::{Feature, TestHarness};

use crate::report::{DayGroup, ListRow, Summary, Totals, group_by_day, list_rows, summary};
use crate::time::{DAY, HOUR, MINUTE, SECOND};
use crate::*;

type Action = TimetrackAction;
type Effect = TimetrackEffect;

/// Sunday 2026-12-06 00:00 UTC.
const SUNDAY: i64 = 20_793 * DAY;
const MONDAY: i64 = SUNDAY + DAY;
/// Central European Time and its summer time.
const CET: i32 = 60;
const CEST: i32 = 120;

fn at(ms: i64) -> Clock {
    Clock {
        now: Millis(ms),
        utc_offset_minutes: 0,
    }
}

fn entry(id: u64, project: Option<u32>, start: i64, stop: i64) -> Entry {
    Entry {
        id: EntryId(id),
        description: format!("entry {id}"),
        project: project.map(ProjectId),
        start: Millis(start),
        stop: Millis(stop),
        utc_offset_minutes: 0,
    }
}

fn project(id: u32, name: &str) -> Project {
    Project {
        id: ProjectId(id),
        name: name.into(),
        color: (id % u32::from(PROJECT_COLORS)) as u8,
    }
}

fn running(description: &str, project: Option<u32>, start: i64) -> RunningTimer {
    RunningTimer {
        description: description.into(),
        project: project.map(ProjectId),
        start: Millis(start),
        utc_offset_minutes: 0,
    }
}

fn saved(entries: Vec<Entry>, projects: Vec<Project>) -> Saved {
    let next_entry = EntryId(entries.iter().map(|e| e.id.0 + 1).max().unwrap_or(0));
    let next_project = ProjectId(projects.iter().map(|p| p.id.0 + 1).max().unwrap_or(0));
    Saved {
        entries,
        projects,
        running: None,
        next_entry,
        next_project,
    }
}

/// A tracker that has loaded `data` and read the clock at `now`.
fn loaded(data: Saved, now: i64) -> TestHarness<Timetrack> {
    let mut harness = TestHarness::<Timetrack>::new(TimetrackState::default());
    harness
        .send(Action::Start)
        .send(Action::Loaded(Ok(data)))
        .send(Action::ClockRead(at(now)));
    harness.take_effects();
    harness
}

/// The state right after `data` has loaded and the clock read `now`.
fn state_of(data: Saved, now: i64) -> TimetrackState {
    TimetrackState {
        storage: Storage::Ready(Saving::Idle),
        save_error: None,
        timer: data.running.map_or(Timer::Idle, Timer::Running),
        entries: data.entries,
        projects: data.projects,
        pending: None,
        clock: Some(at(now)),
        draft: Draft::default(),
        project_name: String::new(),
        next_entry: data.next_entry,
        next_project: data.next_project,
    }
}

/// Finishes the save in flight, which must be the only effect.
fn finish_save(harness: &mut TestHarness<Timetrack>) -> Saved {
    let effects = harness.take_effects();
    let [Effect::Save(saved)] = effects.as_slice() else {
        panic!("expected one save, got {effects:?}");
    };
    let saved = saved.clone();
    harness.send(Action::SaveFinished(Ok(())));
    saved
}

// --- Loading ---------------------------------------------------------------

#[test]
fn start_reads_the_file_and_the_clock() {
    let mut harness = TestHarness::<Timetrack>::new(TimetrackState::default());
    harness.send(Action::Start);

    assert_eq!(harness.state, TimetrackState::default());
    assert_eq!(
        harness.emitted_effects,
        vec![Effect::Load, Effect::ReadClock]
    );
    assert_eq!(harness.subscriptions(), vec![]);
}

#[test]
fn loading_takes_the_saved_data_and_saves_nothing() {
    let data = saved(
        vec![entry(3, Some(1), SUNDAY, SUNDAY + HOUR)],
        vec![project(1, "Work")],
    );
    let mut harness = TestHarness::<Timetrack>::new(TimetrackState::default());
    harness.send(Action::Loaded(Ok(data.clone())));

    let mut expected = state_of(data, 0);
    expected.clock = None;
    assert_eq!(harness.state, expected);
    assert_eq!(harness.state.next_entry, EntryId(4));
    assert_eq!(harness.state.next_project, ProjectId(2));
    assert_eq!(harness.emitted_effects, vec![]);
    assert_eq!(harness.subscriptions(), vec![]);
}

#[test]
fn a_saved_running_timer_runs_on_and_ticks() {
    let mut data = saved(vec![], vec![]);
    data.running = Some(running("writing", None, SUNDAY));
    let harness = loaded(data.clone(), SUNDAY + MINUTE);

    assert_eq!(harness.state, state_of(data, SUNDAY + MINUTE));
    assert_eq!(harness.state.elapsed(), Some(Millis(MINUTE)));
    assert_eq!(harness.subscriptions(), vec![TimetrackSubscription::Tick]);
}

#[test]
fn ids_continue_past_the_largest_loaded_one() {
    // A file edited by hand can list ids at or past its next ids.
    let mut data = saved(
        vec![entry(7, None, SUNDAY, SUNDAY + HOUR)],
        vec![project(5, "Home")],
    );
    data.next_entry = EntryId(2);
    data.next_project = ProjectId(5);
    let harness = loaded(data, SUNDAY);

    assert_eq!(harness.state.next_entry, EntryId(8));
    assert_eq!(harness.state.next_project, ProjectId(6));
}

#[test]
fn larger_saved_ids_are_kept() {
    let mut data = saved(vec![entry(1, None, SUNDAY, SUNDAY + HOUR)], vec![]);
    data.next_entry = EntryId(40);
    data.next_project = ProjectId(9);
    let harness = loaded(data, SUNDAY);

    assert_eq!(harness.state.next_entry, EntryId(40));
    assert_eq!(harness.state.next_project, ProjectId(9));
}

#[test]
fn a_file_that_cannot_be_read_is_never_overwritten() {
    let mut harness = TestHarness::<Timetrack>::new(TimetrackState::default());
    harness
        .send(Action::Start)
        .send(Action::Loaded(Err("entries.json: expected value".into())))
        .send(Action::ClockRead(at(SUNDAY)));
    harness.take_effects();

    assert_eq!(
        harness.state.storage,
        Storage::Broken("entries.json: expected value".into())
    );

    // Changes still work, in memory only.
    harness
        .send(Action::ProjectNameChanged("Work".into()))
        .send(Action::AddProject)
        .send(Action::StartTimer)
        .send(Action::ClockRead(at(SUNDAY + SECOND)));
    assert_eq!(harness.state.projects, vec![project(0, "Work")]);
    assert_eq!(
        harness.state.timer,
        Timer::Running(running("", None, SUNDAY + SECOND))
    );
    assert_eq!(harness.emitted_effects, vec![Effect::ReadClock]);
}

#[test]
fn a_second_load_changes_nothing() {
    let data = saved(vec![entry(1, None, SUNDAY, SUNDAY + HOUR)], vec![]);
    let mut harness = loaded(data.clone(), SUNDAY);
    harness
        .send(Action::Loaded(Ok(saved(vec![], vec![]))))
        .send(Action::Loaded(Err("gone".into())));

    assert_eq!(harness.state, state_of(data, SUNDAY));
    assert_eq!(harness.emitted_effects, vec![]);
}

#[test]
fn the_clock_can_be_read_before_the_file() {
    let mut harness = TestHarness::<Timetrack>::new(TimetrackState::default());
    harness
        .send(Action::ClockRead(at(SUNDAY)))
        .send(Action::Loaded(Ok(saved(vec![], vec![]))));

    assert_eq!(harness.state, state_of(saved(vec![], vec![]), SUNDAY));
    assert_eq!(harness.emitted_effects, vec![]);
}

#[test]
fn changes_wait_until_the_file_is_read() {
    let mut harness = TestHarness::<Timetrack>::new(TimetrackState::default());
    harness
        .send(Action::ProjectNameChanged("Work".into()))
        .send(Action::DescriptionChanged("notes".into()))
        .send(Action::AddProject)
        .send(Action::StartTimer)
        .send(Action::StopTimer)
        .send(Action::Continue(EntryId(0)))
        .send(Action::Delete(EntryId(0)));

    let expected = TimetrackState {
        project_name: "Work".into(),
        draft: Draft {
            description: "notes".into(),
            project: None,
        },
        ..TimetrackState::default()
    };
    assert_eq!(harness.state, expected);
    assert_eq!(harness.emitted_effects, vec![]);
}

// --- The timer ------------------------------------------------------------

#[test]
fn a_clock_reading_without_an_intent_only_sets_the_clock() {
    let data = saved(vec![], vec![]);
    let mut harness = loaded(data.clone(), SUNDAY);
    harness.send(Action::ClockRead(at(SUNDAY + HOUR)));

    assert_eq!(harness.state, state_of(data, SUNDAY + HOUR));
    assert_eq!(harness.emitted_effects, vec![]);
}

#[test]
fn start_waits_for_the_clock_then_runs_the_draft() {
    let data = saved(vec![], vec![project(0, "Work")]);
    let mut harness = loaded(data.clone(), SUNDAY);
    harness
        .send(Action::DescriptionChanged("  review  ".into()))
        .send(Action::ProjectPicked(Some(ProjectId(0))))
        .send(Action::StartTimer);

    let mut expected = state_of(data.clone(), SUNDAY);
    expected.draft = Draft {
        description: "  review  ".into(),
        project: Some(ProjectId(0)),
    };
    expected.pending = Some(Intent::Start);
    assert_eq!(harness.state, expected);
    assert_eq!(harness.take_effects(), vec![Effect::ReadClock]);
    assert_eq!(
        harness.subscriptions(),
        vec![TimetrackSubscription::DayEnds { at: Millis(MONDAY) }]
    );

    // Pressing again while the clock is read does nothing.
    harness.send(Action::StartTimer).send(Action::StopTimer);
    assert_eq!(harness.state, expected);
    assert_eq!(harness.take_effects(), vec![]);

    harness.send(Action::ClockRead(Clock {
        now: Millis(SUNDAY + HOUR),
        utc_offset_minutes: CET,
    }));
    let timer = RunningTimer {
        description: "review".into(),
        project: Some(ProjectId(0)),
        start: Millis(SUNDAY + HOUR),
        utc_offset_minutes: CET,
    };
    let mut expected = state_of(data, SUNDAY);
    expected.clock = Some(Clock {
        now: Millis(SUNDAY + HOUR),
        utc_offset_minutes: CET,
    });
    expected.timer = Timer::Running(timer.clone());
    expected.storage = Storage::Ready(Saving::InFlight { dirty: false });
    assert_eq!(harness.state, expected);
    assert_eq!(harness.state.elapsed(), Some(Millis(0)));
    assert_eq!(
        harness.take_effects(),
        vec![Effect::Save(Saved {
            running: Some(timer),
            ..saved(vec![], vec![project(0, "Work")])
        })]
    );
    assert_eq!(harness.subscriptions(), vec![TimetrackSubscription::Tick]);
}

#[test]
fn stop_waits_for_the_clock_then_records_an_entry() {
    let mut data = saved(vec![entry(4, None, SUNDAY, SUNDAY + HOUR)], vec![]);
    data.running = Some(RunningTimer {
        utc_offset_minutes: CET,
        ..running("review", Some(2), SUNDAY + 2 * HOUR)
    });
    let mut harness = loaded(data.clone(), SUNDAY + 2 * HOUR);
    harness.send(Action::StopTimer);

    let mut expected = state_of(data.clone(), SUNDAY + 2 * HOUR);
    expected.pending = Some(Intent::Stop);
    assert_eq!(harness.state, expected);
    assert_eq!(harness.take_effects(), vec![Effect::ReadClock]);
    assert_eq!(harness.subscriptions(), vec![TimetrackSubscription::Tick]);

    harness
        .send(Action::StopTimer)
        .send(Action::StartTimer)
        .send(Action::Continue(EntryId(4)));
    assert_eq!(harness.state, expected);
    assert_eq!(harness.take_effects(), vec![]);

    harness.send(Action::ClockRead(at(SUNDAY + 3 * HOUR)));
    let recorded = Entry {
        id: EntryId(5),
        description: "review".into(),
        project: Some(ProjectId(2)),
        start: Millis(SUNDAY + 2 * HOUR),
        stop: Millis(SUNDAY + 3 * HOUR),
        utc_offset_minutes: CET,
    };
    let mut expected = state_of(data, SUNDAY + 3 * HOUR);
    expected.timer = Timer::Idle;
    expected.entries.push(recorded.clone());
    expected.next_entry = EntryId(6);
    expected.storage = Storage::Ready(Saving::InFlight { dirty: false });
    assert_eq!(harness.state, expected);
    assert_eq!(harness.state.elapsed(), None);
    assert_eq!(
        harness.take_effects(),
        vec![Effect::Save(Saved {
            entries: vec![entry(4, None, SUNDAY, SUNDAY + HOUR), recorded],
            projects: vec![],
            running: None,
            next_entry: EntryId(6),
            next_project: ProjectId(0),
        })]
    );
    assert_eq!(
        harness.subscriptions(),
        vec![TimetrackSubscription::DayEnds { at: Millis(MONDAY) }]
    );
}

#[test]
fn a_clock_that_went_back_records_an_empty_entry() {
    let mut data = saved(vec![], vec![]);
    data.running = Some(running("x", None, SUNDAY + HOUR));
    let mut harness = loaded(data, SUNDAY + HOUR);
    harness
        .send(Action::StopTimer)
        .send(Action::ClockRead(at(SUNDAY)));

    assert_eq!(
        harness.state.entries,
        vec![Entry {
            description: "x".into(),
            ..entry(0, None, SUNDAY + HOUR, SUNDAY + HOUR)
        }]
    );
}

#[test]
fn start_while_running_and_stop_while_idle_do_nothing() {
    let data = saved(vec![], vec![]);
    let mut harness = loaded(data.clone(), SUNDAY);
    harness.send(Action::StopTimer);
    assert_eq!(harness.state, state_of(data, SUNDAY));
    assert_eq!(harness.take_effects(), vec![]);

    let mut data = saved(vec![], vec![]);
    data.running = Some(running("x", None, SUNDAY));
    let mut harness = loaded(data.clone(), SUNDAY);
    harness.send(Action::StartTimer);
    assert_eq!(harness.state, state_of(data, SUNDAY));
    assert_eq!(harness.take_effects(), vec![]);
}

#[test]
fn continue_starts_a_timer_like_the_entry() {
    let data = saved(
        vec![Entry {
            description: "design".into(),
            ..entry(2, Some(1), SUNDAY, SUNDAY + HOUR)
        }],
        vec![project(1, "Work")],
    );
    let mut harness = loaded(data.clone(), SUNDAY + HOUR);
    harness
        .send(Action::DescriptionChanged("draft stays".into()))
        .send(Action::Continue(EntryId(2)));
    assert_eq!(harness.state.pending, Some(Intent::Continue(EntryId(2))));
    assert_eq!(harness.take_effects(), vec![Effect::ReadClock]);

    harness.send(Action::Continue(EntryId(2)));
    assert_eq!(harness.take_effects(), vec![]);

    harness.send(Action::ClockRead(Clock {
        now: Millis(SUNDAY + 2 * HOUR),
        utc_offset_minutes: CEST,
    }));
    let timer = RunningTimer {
        utc_offset_minutes: CEST,
        ..running("design", Some(1), SUNDAY + 2 * HOUR)
    };
    let mut expected = state_of(data.clone(), SUNDAY);
    expected.clock = Some(Clock {
        now: Millis(SUNDAY + 2 * HOUR),
        utc_offset_minutes: CEST,
    });
    expected.draft.description = "draft stays".into();
    expected.timer = Timer::Running(timer.clone());
    expected.storage = Storage::Ready(Saving::InFlight { dirty: false });
    assert_eq!(harness.state, expected);
    assert_eq!(
        harness.take_effects(),
        vec![Effect::Save(Saved {
            running: Some(timer),
            ..data
        })]
    );
    assert_eq!(harness.subscriptions(), vec![TimetrackSubscription::Tick]);
}

#[test]
fn continue_while_running_stops_the_running_timer_first() {
    let mut data = saved(
        vec![Entry {
            description: "design".into(),
            ..entry(0, None, SUNDAY, SUNDAY + HOUR)
        }],
        vec![],
    );
    data.running = Some(running("mail", Some(3), SUNDAY + 2 * HOUR));
    let mut harness = loaded(data, SUNDAY + 2 * HOUR);
    harness
        .send(Action::Continue(EntryId(0)))
        .send(Action::ClockRead(at(SUNDAY + 3 * HOUR)));

    assert_eq!(
        harness.state.entries,
        vec![
            Entry {
                description: "design".into(),
                ..entry(0, None, SUNDAY, SUNDAY + HOUR)
            },
            Entry {
                description: "mail".into(),
                ..entry(1, Some(3), SUNDAY + 2 * HOUR, SUNDAY + 3 * HOUR)
            },
        ]
    );
    assert_eq!(
        harness.state.timer,
        Timer::Running(running("design", None, SUNDAY + 3 * HOUR))
    );
    assert_eq!(harness.state.next_entry, EntryId(2));
    assert_eq!(harness.state.pending, None);
}

#[test]
fn continue_of_an_entry_deleted_meanwhile_does_nothing() {
    let data = saved(vec![entry(0, None, SUNDAY, SUNDAY + HOUR)], vec![]);
    let mut harness = loaded(data, SUNDAY + HOUR);
    harness.send(Action::Continue(EntryId(0)));
    assert_eq!(harness.take_effects(), vec![Effect::ReadClock]);
    harness.send(Action::Delete(EntryId(0)));
    finish_save(&mut harness);
    harness.send(Action::ClockRead(at(SUNDAY + 2 * HOUR)));

    let mut expected = state_of(saved(vec![], vec![]), SUNDAY + 2 * HOUR);
    expected.next_entry = EntryId(1);
    assert_eq!(harness.state, expected);
    assert_eq!(harness.emitted_effects, vec![]);
}

#[test]
fn continue_of_an_unknown_entry_does_not_ask_for_the_clock() {
    let data = saved(vec![], vec![]);
    let mut harness = loaded(data.clone(), SUNDAY);
    harness.send(Action::Continue(EntryId(9)));

    assert_eq!(harness.state, state_of(data, SUNDAY));
    assert_eq!(harness.emitted_effects, vec![]);
}

#[test]
fn ticks_only_move_the_clock() {
    let mut data = saved(vec![], vec![]);
    data.running = Some(running("x", None, SUNDAY));
    let mut harness = loaded(data.clone(), SUNDAY);
    harness.send(Action::Ticked(at(SUNDAY + 5 * SECOND)));

    assert_eq!(harness.state, state_of(data, SUNDAY + 5 * SECOND));
    assert_eq!(harness.state.elapsed(), Some(Millis(5 * SECOND)));
    assert_eq!(harness.emitted_effects, vec![]);
    assert_eq!(harness.subscriptions(), vec![TimetrackSubscription::Tick]);
}

#[test]
fn ticks_do_not_complete_an_intent() {
    let mut data = saved(vec![], vec![]);
    data.running = Some(running("x", None, SUNDAY));
    let mut harness = loaded(data, SUNDAY);
    harness
        .send(Action::StopTimer)
        .send(Action::Ticked(at(SUNDAY + SECOND)));

    assert_eq!(harness.state.pending, Some(Intent::Stop));
    assert_eq!(
        harness.state.timer,
        Timer::Running(running("x", None, SUNDAY))
    );
}

#[test]
fn an_idle_timer_waits_for_the_end_of_the_local_day() {
    let data = saved(vec![], vec![]);
    let harness = loaded(data, SUNDAY + 10 * HOUR);
    assert_eq!(
        harness.subscriptions(),
        vec![TimetrackSubscription::DayEnds { at: Millis(MONDAY) }]
    );

    let mut harness = TestHarness::<Timetrack>::new(TimetrackState::default());
    harness.send(Action::ClockRead(Clock {
        now: Millis(SUNDAY + 10 * HOUR),
        utc_offset_minutes: CET,
    }));
    assert_eq!(
        harness.subscriptions(),
        vec![TimetrackSubscription::DayEnds {
            at: Millis(MONDAY - HOUR)
        }]
    );
}

#[test]
fn an_idle_timer_without_a_clock_waits_for_nothing() {
    let mut harness = TestHarness::<Timetrack>::new(TimetrackState::default());
    harness
        .send(Action::Start)
        .send(Action::Loaded(Ok(saved(vec![], vec![]))));
    assert_eq!(harness.state.clock, None);
    assert_eq!(harness.subscriptions(), vec![]);
}

#[test]
fn a_running_timer_ticks_and_does_not_wait_for_the_day() {
    let mut data = saved(vec![], vec![]);
    data.running = Some(running("x", None, SUNDAY));
    let harness = loaded(data, SUNDAY + 23 * HOUR);
    assert_eq!(harness.subscriptions(), vec![TimetrackSubscription::Tick]);
}

#[test]
fn the_end_of_the_day_moves_today_and_waits_for_the_next_one() {
    let data = saved(vec![entry(0, None, SUNDAY, SUNDAY + HOUR)], vec![]);
    let mut harness = loaded(data.clone(), SUNDAY + 23 * HOUR);
    assert_eq!(
        summary(
            &harness.state.entries,
            &harness.state.timer,
            harness.state.clock.unwrap()
        )
        .today
        .total,
        Millis(HOUR)
    );

    harness.send(Action::Ticked(at(MONDAY + 3)));

    assert_eq!(harness.state, state_of(data, MONDAY + 3));
    assert_eq!(harness.emitted_effects, vec![]);
    assert_eq!(
        harness.subscriptions(),
        vec![TimetrackSubscription::DayEnds {
            at: Millis(MONDAY + DAY)
        }]
    );
    let today = summary(&harness.state.entries, &harness.state.timer, at(MONDAY + 3));
    assert_eq!(today.today, Totals::default());
}

#[test]
fn only_ticks_coalesce() {
    let key = |action| Timetrack::coalesce_key(&action);
    assert!(key(Action::Ticked(at(0))).is_some());
    assert_eq!(key(Action::Ticked(at(0))), key(Action::Ticked(at(SECOND))));
    assert_eq!(key(Action::ClockRead(at(0))), None);
    assert_eq!(key(Action::StartTimer), None);
    assert_eq!(key(Action::DescriptionChanged("a".into())), None);
}

#[test]
fn ticks_that_coalesce_leave_the_state_of_the_last_one() {
    let mut data = saved(vec![], vec![]);
    data.running = Some(running("x", None, SUNDAY));
    let (mut both, mut last) = (loaded(data.clone(), SUNDAY), loaded(data, SUNDAY));
    both.send(Action::Ticked(at(SUNDAY + SECOND)))
        .send(Action::Ticked(at(SUNDAY + 2 * SECOND)));
    last.send(Action::Ticked(at(SUNDAY + 2 * SECOND)));

    assert_eq!(both.state, last.state);
    assert_eq!(both.emitted_effects, last.emitted_effects);
}

// --- Entries and projects ---------------------------------------------------

#[test]
fn delete_removes_the_entry_and_saves() {
    let data = saved(
        vec![
            entry(0, None, SUNDAY, SUNDAY + HOUR),
            entry(1, None, SUNDAY + HOUR, SUNDAY + 2 * HOUR),
        ],
        vec![],
    );
    let mut harness = loaded(data.clone(), SUNDAY);
    harness.send(Action::Delete(EntryId(0)));

    let mut expected = state_of(data.clone(), SUNDAY);
    expected.entries.remove(0);
    expected.storage = Storage::Ready(Saving::InFlight { dirty: false });
    assert_eq!(harness.state, expected);
    assert_eq!(
        harness.take_effects(),
        vec![Effect::Save(Saved {
            entries: vec![entry(1, None, SUNDAY + HOUR, SUNDAY + 2 * HOUR)],
            ..data
        })]
    );

    // An id that is not there changes nothing and saves nothing.
    harness.send(Action::Delete(EntryId(0)));
    assert_eq!(harness.state, expected);
    assert_eq!(harness.take_effects(), vec![]);
}

#[test]
fn add_project_names_and_colors_a_new_project() {
    let data = saved(vec![], vec![]);
    let mut harness = loaded(data.clone(), SUNDAY);
    harness
        .send(Action::ProjectNameChanged("  Work ".into()))
        .send(Action::AddProject);

    let mut expected = state_of(data.clone(), SUNDAY);
    expected.projects = vec![project(0, "Work")];
    expected.next_project = ProjectId(1);
    expected.storage = Storage::Ready(Saving::InFlight { dirty: false });
    assert_eq!(harness.state, expected);
    assert_eq!(
        harness.take_effects(),
        vec![Effect::Save(Saved {
            projects: vec![project(0, "Work")],
            next_project: ProjectId(1),
            ..data
        })]
    );
}

#[test]
fn project_colors_cycle_through_the_palette() {
    let mut harness = loaded(saved(vec![], vec![]), SUNDAY);
    for name in ["a", "b", "c", "d", "e", "f"] {
        harness
            .send(Action::ProjectNameChanged(name.into()))
            .send(Action::AddProject);
    }
    let colors: Vec<u8> = harness.state.projects.iter().map(|p| p.color).collect();
    assert_eq!(colors, vec![0, 1, 2, 3, 0, 1]);
}

#[test]
fn a_blank_or_taken_project_name_is_refused() {
    let data = saved(vec![], vec![project(0, "Work")]);
    for name in ["", "   ", "Work", " work "] {
        let mut harness = loaded(data.clone(), SUNDAY);
        harness
            .send(Action::ProjectNameChanged(name.into()))
            .send(Action::AddProject);

        let mut expected = state_of(data.clone(), SUNDAY);
        expected.project_name = name.into();
        assert_eq!(harness.state, expected, "{name:?}");
        assert_eq!(harness.emitted_effects, vec![], "{name:?}");
    }
}

#[test]
fn only_known_projects_can_be_picked() {
    let data = saved(vec![], vec![project(0, "Work")]);
    let mut harness = loaded(data, SUNDAY);
    harness.send(Action::ProjectPicked(Some(ProjectId(0))));
    assert_eq!(harness.state.draft.project, Some(ProjectId(0)));

    harness.send(Action::ProjectPicked(Some(ProjectId(7))));
    assert_eq!(harness.state.draft.project, Some(ProjectId(0)));

    harness.send(Action::ProjectPicked(None));
    assert_eq!(harness.state.draft.project, None);
    assert_eq!(harness.emitted_effects, vec![]);
}

// --- Saving -----------------------------------------------------------------

#[test]
fn changes_during_a_save_wait_for_it_and_go_out_together() {
    let data = saved(vec![entry(0, None, SUNDAY, SUNDAY + HOUR)], vec![]);
    let mut harness = loaded(data.clone(), SUNDAY);
    harness.send(Action::ProjectNameChanged("a".into()));
    harness.send(Action::AddProject);
    let first = harness.take_effects();
    assert_eq!(
        harness.state.storage,
        Storage::Ready(Saving::InFlight { dirty: false })
    );

    harness
        .send(Action::ProjectNameChanged("b".into()))
        .send(Action::AddProject)
        .send(Action::Delete(EntryId(0)));
    assert_eq!(harness.take_effects(), vec![]);
    assert_eq!(
        harness.state.storage,
        Storage::Ready(Saving::InFlight { dirty: true })
    );

    harness.send(Action::SaveFinished(Ok(())));
    assert_eq!(
        harness.state.storage,
        Storage::Ready(Saving::InFlight { dirty: false })
    );
    assert_eq!(first.len(), 1);
    assert_eq!(
        harness.take_effects(),
        vec![Effect::Save(harness.state.saved())]
    );
    assert_eq!(
        harness.state.saved(),
        Saved {
            entries: vec![],
            projects: vec![project(0, "a"), project(1, "b")],
            running: None,
            next_entry: EntryId(1),
            next_project: ProjectId(2),
        }
    );

    harness.send(Action::SaveFinished(Ok(())));
    assert_eq!(harness.state.storage, Storage::Ready(Saving::Idle));
    assert_eq!(harness.take_effects(), vec![]);
}

#[test]
fn the_last_save_to_land_holds_the_latest_data() {
    // Whatever the interleaving, saves go out one at a time and the last one
    // is the final state.
    let mut harness = loaded(saved(vec![], vec![]), SUNDAY);
    let mut in_flight = 0;
    let mut last = None;
    for step in 0..12u32 {
        harness
            .send(Action::ProjectNameChanged(format!("p{step}")))
            .send(Action::AddProject);
        for effect in harness.take_effects() {
            let Effect::Save(saved) = effect else {
                panic!("unexpected {effect:?}")
            };
            in_flight += 1;
            last = Some(saved);
        }
        assert!(in_flight <= 1, "two saves in flight at step {step}");
        if step % 3 == 2 {
            harness.send(Action::SaveFinished(Ok(())));
            in_flight -= 1;
            for effect in harness.take_effects() {
                let Effect::Save(saved) = effect else {
                    panic!("unexpected {effect:?}")
                };
                in_flight += 1;
                last = Some(saved);
            }
        }
    }
    while in_flight > 0 {
        harness.send(Action::SaveFinished(Ok(())));
        in_flight -= 1;
        if let Some(Effect::Save(saved)) = harness.take_effects().pop() {
            in_flight += 1;
            last = Some(saved);
        }
    }
    assert_eq!(last, Some(harness.state.saved()));
    assert_eq!(harness.state.projects.len(), 12);
}

#[test]
fn a_failed_save_is_shown_until_one_succeeds() {
    let mut harness = loaded(saved(vec![], vec![]), SUNDAY);
    harness
        .send(Action::ProjectNameChanged("a".into()))
        .send(Action::AddProject);
    harness.take_effects();
    harness.send(Action::SaveFinished(Err("disk full".into())));

    assert_eq!(harness.state.save_error, Some("disk full".into()));
    assert_eq!(harness.state.storage, Storage::Ready(Saving::Idle));
    assert_eq!(harness.take_effects(), vec![]);

    // The next change saves everything again.
    harness
        .send(Action::ProjectNameChanged("b".into()))
        .send(Action::AddProject);
    let saved = finish_save(&mut harness);
    assert_eq!(saved.projects, vec![project(0, "a"), project(1, "b")]);
    assert_eq!(harness.state.save_error, None);
    assert_eq!(harness.state.storage, Storage::Ready(Saving::Idle));
}

#[test]
fn a_failed_save_with_newer_changes_saves_them() {
    let mut harness = loaded(saved(vec![], vec![]), SUNDAY);
    harness
        .send(Action::ProjectNameChanged("a".into()))
        .send(Action::AddProject)
        .send(Action::ProjectNameChanged("b".into()))
        .send(Action::AddProject);
    harness.take_effects();
    harness.send(Action::SaveFinished(Err("disk full".into())));

    assert_eq!(harness.state.save_error, Some("disk full".into()));
    assert_eq!(
        harness.take_effects(),
        vec![Effect::Save(harness.state.saved())]
    );
}

#[test]
fn a_save_finish_without_a_save_is_ignored() {
    let data = saved(vec![], vec![]);
    let mut harness = loaded(data.clone(), SUNDAY);
    harness.send(Action::SaveFinished(Err("stray".into())));

    assert_eq!(harness.state, state_of(data, SUNDAY));
    assert_eq!(harness.emitted_effects, vec![]);

    let mut broken = TestHarness::<Timetrack>::new(TimetrackState::default());
    broken
        .send(Action::Loaded(Err("bad".into())))
        .send(Action::SaveFinished(Ok(())));
    assert_eq!(broken.state.storage, Storage::Broken("bad".into()));
    assert_eq!(broken.emitted_effects, vec![]);
}

#[test]
fn drafts_are_not_saved() {
    let data = saved(vec![], vec![]);
    let mut harness = loaded(data.clone(), SUNDAY);
    harness
        .send(Action::DescriptionChanged("x".into()))
        .send(Action::ProjectNameChanged("y".into()));

    let mut expected = state_of(data, SUNDAY);
    expected.draft.description = "x".into();
    expected.project_name = "y".into();
    assert_eq!(harness.state, expected);
    assert_eq!(harness.emitted_effects, vec![]);
}

#[test]
fn the_action_schema_lists_every_action() {
    let schema = serde_json::to_string(&schemars::schema_for!(TimetrackAction)).unwrap();
    for name in [
        "ClockRead",
        "Ticked",
        "Loaded",
        "SaveFinished",
        "AddProject",
    ] {
        assert!(schema.contains(name), "{name}");
    }
}

// --- Report ----------------------------------------------------------------

fn ids(group: &DayGroup<'_>) -> Vec<u64> {
    group.entries.iter().map(|e| e.id.0).collect()
}

#[test]
fn entries_group_by_day_latest_first() {
    let entries = vec![
        entry(0, None, SUNDAY + 9 * HOUR, SUNDAY + 10 * HOUR),
        entry(1, None, MONDAY + 8 * HOUR, MONDAY + 8 * HOUR + 30 * MINUTE),
        entry(
            2,
            None,
            SUNDAY + 13 * HOUR,
            SUNDAY + 13 * HOUR + 15 * MINUTE,
        ),
        entry(3, None, MONDAY + 7 * HOUR, MONDAY + 7 * HOUR + 10 * MINUTE),
    ];
    let groups = group_by_day(&entries);

    assert_eq!(groups.len(), 2);
    assert_eq!(groups[0].day, Day(20_794));
    assert_eq!(ids(&groups[0]), vec![1, 3]);
    assert_eq!(groups[0].total, Millis(40 * MINUTE));
    assert_eq!(groups[1].day, Day(20_793));
    assert_eq!(ids(&groups[1]), vec![2, 0]);
    assert_eq!(groups[1].total, Millis(75 * MINUTE));
    assert_eq!(group_by_day(&[]), vec![]);
}

#[test]
fn entries_that_start_together_list_the_newest_first() {
    let entries = vec![
        entry(4, None, SUNDAY, SUNDAY + HOUR),
        entry(9, None, SUNDAY, SUNDAY + HOUR),
    ];
    assert_eq!(ids(&group_by_day(&entries)[0]), vec![9, 4]);
}

#[test]
fn an_entry_past_midnight_counts_on_its_start_day() {
    // 23:00 Sunday to 01:00 Monday.
    let entries = vec![entry(0, None, MONDAY - HOUR, MONDAY + HOUR)];
    let groups = group_by_day(&entries);

    assert_eq!(groups.len(), 1);
    assert_eq!(groups[0].day, Day(20_793));
    assert_eq!(groups[0].total, Millis(2 * HOUR));

    let monday = summary(&entries, &Timer::Idle, at(MONDAY + 2 * HOUR));
    assert_eq!(monday.today, Totals::default());
    let sunday = summary(&entries, &Timer::Idle, at(MONDAY - MINUTE));
    assert_eq!(sunday.today.total, Millis(2 * HOUR));
}

#[test]
fn an_entry_keeps_its_day_when_the_offset_changes() {
    // 22:30 UTC on Sunday is 23:30 in winter time and 00:30 Monday in summer
    // time. Each entry counts on the day its own offset gives.
    let winter = Entry {
        utc_offset_minutes: CET,
        ..entry(0, None, MONDAY - 90 * MINUTE, MONDAY - 60 * MINUTE)
    };
    let summer = Entry {
        utc_offset_minutes: CEST,
        ..entry(1, None, MONDAY - 90 * MINUTE, MONDAY - 60 * MINUTE)
    };
    let entries = vec![winter, summer];
    let groups = group_by_day(&entries);

    assert_eq!(groups[0].day, Day(20_794));
    assert_eq!(ids(&groups[0]), vec![1]);
    assert_eq!(groups[1].day, Day(20_793));
    assert_eq!(ids(&groups[1]), vec![0]);

    // Read on Monday in summer time, only the summer entry is today's.
    let clock = Clock {
        now: Millis(MONDAY + 8 * HOUR),
        utc_offset_minutes: CEST,
    };
    let today = summary(&entries, &Timer::Idle, clock).today;
    assert_eq!(today.total, Millis(30 * MINUTE));
}

#[test]
fn list_rows_put_each_day_before_its_entries() {
    let entries = vec![
        entry(0, None, SUNDAY, SUNDAY + HOUR),
        entry(1, None, MONDAY, MONDAY + 2 * HOUR),
        entry(2, None, MONDAY + 3 * HOUR, MONDAY + 4 * HOUR),
    ];
    assert_eq!(
        list_rows(&entries),
        vec![
            ListRow::Day {
                day: Day(20_794),
                total: Millis(3 * HOUR),
            },
            ListRow::Entry(&entries[2]),
            ListRow::Entry(&entries[1]),
            ListRow::Day {
                day: Day(20_793),
                total: Millis(HOUR),
            },
            ListRow::Entry(&entries[0]),
        ]
    );
}

#[test]
fn the_summary_counts_today_and_the_week_per_project() {
    let wednesday = MONDAY + 2 * DAY;
    let entries = vec![
        // Last week's Sunday: in neither.
        entry(0, Some(1), SUNDAY, SUNDAY + HOUR),
        // Monday.
        entry(1, Some(1), MONDAY, MONDAY + 2 * HOUR),
        entry(2, None, MONDAY + 3 * HOUR, MONDAY + 4 * HOUR),
        // Wednesday, today.
        entry(3, Some(2), wednesday, wednesday + 30 * MINUTE),
        entry(4, Some(1), wednesday + HOUR, wednesday + 2 * HOUR),
        // Next Monday: in neither.
        entry(5, Some(1), MONDAY + 7 * DAY, MONDAY + 7 * DAY + HOUR),
    ];
    let timer = Timer::Running(running("x", Some(2), wednesday + 3 * HOUR));
    let clock = at(wednesday + 3 * HOUR + 10 * MINUTE);

    assert_eq!(
        summary(&entries, &timer, clock),
        Summary {
            today: Totals {
                total: Millis(HOUR + 40 * MINUTE),
                by_project: vec![
                    (Some(ProjectId(1)), Millis(HOUR)),
                    (Some(ProjectId(2)), Millis(40 * MINUTE)),
                ],
            },
            week: Totals {
                total: Millis(4 * HOUR + 40 * MINUTE),
                by_project: vec![
                    (None, Millis(HOUR)),
                    (Some(ProjectId(1)), Millis(3 * HOUR)),
                    (Some(ProjectId(2)), Millis(40 * MINUTE)),
                ],
            },
        }
    );
}

#[test]
fn the_week_ends_on_sunday() {
    let entries = vec![entry(0, None, SUNDAY, SUNDAY + HOUR)];
    let on_sunday = summary(&entries, &Timer::Idle, at(SUNDAY + 20 * HOUR));
    assert_eq!(on_sunday.week.total, Millis(HOUR));
    let on_monday = summary(&entries, &Timer::Idle, at(MONDAY));
    assert_eq!(on_monday.week, Totals::default());
}

#[test]
fn a_timer_started_yesterday_counts_on_yesterday() {
    let timer = Timer::Running(running("x", None, MONDAY - HOUR));
    let today = summary(&[], &timer, at(MONDAY + HOUR));
    assert_eq!(today.today, Totals::default());
    assert_eq!(today.week, Totals::default());
    let week = summary(&[], &timer, at(MONDAY + DAY));
    assert_eq!(week.week, Totals::default());
}

// --- The file -----------------------------------------------------------------

#[test]
fn the_file_is_where_the_environment_says() {
    use std::path::PathBuf;

    assert_eq!(
        data_file(Some("/tmp/t.json"), Some("/xdg"), Some("/home/u")),
        Some(PathBuf::from("/tmp/t.json"))
    );
    assert_eq!(
        data_file(None, Some("/xdg"), Some("/home/u")),
        Some(PathBuf::from("/xdg/silon-timetrack/entries.json"))
    );
    assert_eq!(
        data_file(Some(""), Some(""), Some("/home/u")),
        Some(PathBuf::from(
            "/home/u/.local/share/silon-timetrack/entries.json"
        ))
    );
    assert_eq!(data_file(None, None, None), None);
    assert_eq!(data_file(None, None, Some("")), None);
}

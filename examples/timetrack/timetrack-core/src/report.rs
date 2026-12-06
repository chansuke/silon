//! What the entry list and the summary show, derived from the entries.

use std::collections::BTreeMap;

use crate::time::{Clock, Day, Millis};
use crate::{Entry, ProjectId, Timer};

/// The entries of one local day.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DayGroup<'a> {
    pub day: Day,
    pub total: Millis,
    /// Latest start first.
    pub entries: Vec<&'a Entry>,
}

/// Groups entries by the local day they start on, latest day first. An
/// entry that runs past midnight counts in full on the day it starts, as a
/// paper timesheet would have it: splitting it would show one entry twice.
pub fn group_by_day(entries: &[Entry]) -> Vec<DayGroup<'_>> {
    let mut sorted: Vec<&Entry> = entries.iter().collect();
    sorted.sort_by_key(|entry| std::cmp::Reverse((entry.day(), entry.start, entry.id)));
    let mut groups: Vec<DayGroup<'_>> = Vec::new();
    for entry in sorted {
        match groups.last_mut() {
            Some(group) if group.day == entry.day() => {
                group.total.0 += entry.duration().0;
                group.entries.push(entry);
            }
            _ => groups.push(DayGroup {
                day: entry.day(),
                total: entry.duration(),
                entries: vec![entry],
            }),
        }
    }
    groups
}

/// A line of the entry list: a day heading or one of its entries.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ListRow<'a> {
    Day { day: Day, total: Millis },
    Entry(&'a Entry),
}

/// The days of [`group_by_day`], each heading followed by its entries.
pub fn list_rows(entries: &[Entry]) -> Vec<ListRow<'_>> {
    group_by_day(entries)
        .into_iter()
        .flat_map(|group| {
            let heading = ListRow::Day {
                day: group.day,
                total: group.total,
            };
            std::iter::once(heading).chain(group.entries.into_iter().map(ListRow::Entry))
        })
        .collect()
}

/// Tracked time in some period.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Totals {
    pub total: Millis,
    /// Per project, no project first, then by id.
    pub by_project: Vec<(Option<ProjectId>, Millis)>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Summary {
    pub today: Totals,
    /// Since Monday.
    pub week: Totals,
}

/// Today's and this week's time at `clock`, counting the running timer up
/// to `clock.now`. Today is the local day of the reading; each entry counts
/// on its own start day, as in [`group_by_day`].
pub fn summary(entries: &[Entry], timer: &Timer, clock: Clock) -> Summary {
    let today = Day::of(clock.now, clock.utc_offset_minutes);
    let monday = today.week_start();
    let running = match timer {
        Timer::Idle => None,
        Timer::Running(running) => Some((
            Day::of(running.start, running.utc_offset_minutes),
            running.project,
            running.start.until(clock.now),
        )),
    };
    let spans = entries
        .iter()
        .map(|entry| (entry.day(), entry.project, entry.duration()))
        .chain(running);

    let mut by_day: (Tally, Tally) = Default::default();
    for (day, project, length) in spans {
        if day == today {
            by_day.0.add(project, length);
        }
        if monday <= day && day < Day(monday.0 + 7) {
            by_day.1.add(project, length);
        }
    }
    Summary {
        today: by_day.0.totals(),
        week: by_day.1.totals(),
    }
}

#[derive(Default)]
struct Tally(BTreeMap<Option<ProjectId>, Millis>);

impl Tally {
    fn add(&mut self, project: Option<ProjectId>, length: Millis) {
        self.0.entry(project).or_default().0 += length.0;
    }

    fn totals(self) -> Totals {
        Totals {
            total: Millis(self.0.values().map(|length| length.0).sum()),
            by_project: self.0.into_iter().collect(),
        }
    }
}

//! Pure time tracker: no GPUI, no async runtime, no IO, no clock. The runner
//! reads the clock and the file; this crate decides what they mean.
//!
//! Starting and stopping the timer needs the time, so a button only records
//! an [`Intent`] and asks for a [`Clock`] reading, which completes it.
//! Saves go out one at a time: a newer snapshot waits for the older one to
//! land, so an older one can never overwrite it.

pub mod report;
pub mod time;

use std::path::PathBuf;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use silon_core::{Command, Feature};

pub use time::{Clock, Day, Millis};

/// How many project colors there are. The app maps each index to a theme
/// token.
pub const PROJECT_COLORS: u8 = 4;

#[derive(
    Clone,
    Copy,
    Debug,
    Default,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    Serialize,
    Deserialize,
    JsonSchema,
)]
#[serde(transparent)]
pub struct EntryId(pub u64);

#[derive(
    Clone,
    Copy,
    Debug,
    Default,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    Serialize,
    Deserialize,
    JsonSchema,
)]
#[serde(transparent)]
pub struct ProjectId(pub u32);

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Project {
    pub id: ProjectId,
    pub name: String,
    /// Below [`PROJECT_COLORS`].
    pub color: u8,
}

/// A stretch of tracked time.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Entry {
    pub id: EntryId,
    pub description: String,
    pub project: Option<ProjectId>,
    pub start: Millis,
    pub stop: Millis,
    /// The UTC offset when the entry started. Its day is the local day of
    /// `start` at this offset, so it stays put when the offset changes later
    /// (daylight saving time, travel).
    pub utc_offset_minutes: i32,
}

impl Entry {
    pub fn duration(&self) -> Millis {
        self.start.until(self.stop)
    }

    pub fn day(&self) -> Day {
        Day::of(self.start, self.utc_offset_minutes)
    }
}

/// The timer while it runs: the entry it will become when it stops.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct RunningTimer {
    pub description: String,
    pub project: Option<ProjectId>,
    pub start: Millis,
    pub utc_offset_minutes: i32,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Timer {
    #[default]
    Idle,
    Running(RunningTimer),
}

/// A press of Start, Stop or Continue that waits for the time.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Intent {
    Start,
    Stop,
    /// Starts a timer with the description and project of this entry,
    /// stopping the running one first.
    Continue(EntryId),
}

/// What is kept in the file.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Saved {
    pub entries: Vec<Entry>,
    pub projects: Vec<Project>,
    pub running: Option<RunningTimer>,
    pub next_entry: EntryId,
    pub next_project: ProjectId,
}

/// Whether the saves of a loaded file can go out.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Saving {
    #[default]
    Idle,
    /// One save has not finished yet. `dirty` says the data changed since
    /// it was taken.
    InFlight { dirty: bool },
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Storage {
    /// The file has not been read yet. Changes wait for it.
    #[default]
    Loading,
    Ready(Saving),
    /// The file could not be read. It is never written, so that what it
    /// holds is not lost; changes stay in memory.
    Broken(String),
}

/// The timer's description and project before it starts.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Draft {
    pub description: String,
    pub project: Option<ProjectId>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TimetrackState {
    pub storage: Storage,
    /// Why the last save failed, until one succeeds.
    pub save_error: Option<String>,
    pub entries: Vec<Entry>,
    pub projects: Vec<Project>,
    pub timer: Timer,
    pub pending: Option<Intent>,
    /// The latest reading of the clock.
    pub clock: Option<Clock>,
    pub draft: Draft,
    /// The name typed for a new project.
    pub project_name: String,
    pub next_entry: EntryId,
    pub next_project: ProjectId,
}

impl TimetrackState {
    /// What the file should hold now.
    pub fn saved(&self) -> Saved {
        Saved {
            entries: self.entries.clone(),
            projects: self.projects.clone(),
            running: match &self.timer {
                Timer::Idle => None,
                Timer::Running(running) => Some(running.clone()),
            },
            next_entry: self.next_entry,
            next_project: self.next_project,
        }
    }

    pub fn project(&self, id: ProjectId) -> Option<&Project> {
        self.projects.iter().find(|project| project.id == id)
    }

    /// How long the running timer has run at the latest reading.
    pub fn elapsed(&self) -> Option<Millis> {
        let Timer::Running(running) = &self.timer else {
            return None;
        };
        let now = self.clock.map_or(running.start, |clock| clock.now);
        Some(running.start.until(now))
    }

    /// Changes to saved data wait until the file has been read.
    fn takes_changes(&self) -> bool {
        self.storage != Storage::Loading
    }

    fn load(&mut self, saved: Saved) {
        let next_entry = saved.entries.iter().map(|e| e.id.0 + 1).max();
        let next_project = saved.projects.iter().map(|p| p.id.0 + 1).max();
        self.next_entry = EntryId(saved.next_entry.0.max(next_entry.unwrap_or(0)));
        self.next_project = ProjectId(saved.next_project.0.max(next_project.unwrap_or(0)));
        self.entries = saved.entries;
        self.projects = saved.projects;
        self.timer = saved.running.map_or(Timer::Idle, Timer::Running);
        self.storage = Storage::Ready(Saving::Idle);
    }

    /// Saves the data now, or after the save in flight if there is one.
    fn changed(&mut self) -> Command<TimetrackEffect> {
        match &mut self.storage {
            Storage::Ready(saving @ Saving::Idle) => {
                *saving = Saving::InFlight { dirty: false };
                Command::perform(TimetrackEffect::Save(self.saved()))
            }
            Storage::Ready(Saving::InFlight { dirty }) => {
                *dirty = true;
                Command::none()
            }
            Storage::Loading | Storage::Broken(_) => Command::none(),
        }
    }

    fn save_finished(&mut self, result: Result<(), String>) -> Command<TimetrackEffect> {
        let Storage::Ready(Saving::InFlight { dirty }) = self.storage else {
            return Command::none();
        };
        self.save_error = result.err();
        self.storage = Storage::Ready(Saving::Idle);
        if dirty {
            self.changed()
        } else {
            Command::none()
        }
    }

    /// Records an intent and asks for the time to complete it.
    fn intend(&mut self, intent: Intent) -> Command<TimetrackEffect> {
        self.pending = Some(intent);
        Command::perform(TimetrackEffect::ReadClock)
    }

    /// Completes the pending intent, if any, at `clock`.
    fn clock_read(&mut self, clock: Clock) -> Command<TimetrackEffect> {
        self.clock = Some(clock);
        let changed = match self.pending.take() {
            None => false,
            Some(Intent::Start) => {
                let draft = std::mem::take(&mut self.draft);
                self.start(draft.description.trim().to_owned(), draft.project, clock)
            }
            Some(Intent::Stop) => self.stop(clock),
            Some(Intent::Continue(id)) => match self.entries.iter().find(|e| e.id == id) {
                Some(entry) => {
                    let (description, project) = (entry.description.clone(), entry.project);
                    self.stop(clock);
                    self.start(description, project, clock)
                }
                None => false,
            },
        };
        if changed {
            self.changed()
        } else {
            Command::none()
        }
    }

    fn start(&mut self, description: String, project: Option<ProjectId>, clock: Clock) -> bool {
        if self.timer != Timer::Idle {
            return false;
        }
        self.timer = Timer::Running(RunningTimer {
            description,
            project,
            start: clock.now,
            utc_offset_minutes: clock.utc_offset_minutes,
        });
        true
    }

    /// Turns the running timer into an entry ending at `clock`, or not before
    /// it started.
    fn stop(&mut self, clock: Clock) -> bool {
        let Timer::Running(running) = std::mem::take(&mut self.timer) else {
            return false;
        };
        self.entries.push(Entry {
            id: self.next_entry,
            description: running.description,
            project: running.project,
            start: running.start,
            stop: running.start.max(clock.now),
            utc_offset_minutes: running.utc_offset_minutes,
        });
        self.next_entry.0 += 1;
        true
    }

    fn add_project(&mut self) -> Command<TimetrackEffect> {
        let name = self.project_name.trim();
        let taken = self
            .projects
            .iter()
            .any(|project| project.name.to_lowercase() == name.to_lowercase());
        if name.is_empty() || taken {
            return Command::none();
        }
        let id = self.next_project;
        self.projects.push(Project {
            id,
            name: name.to_owned(),
            color: (id.0 % u32::from(PROJECT_COLORS)) as u8,
        });
        self.next_project.0 += 1;
        self.project_name.clear();
        self.changed()
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub enum TimetrackAction {
    /// Reads the file and the clock. Dispatched once at startup.
    Start,
    /// The file as read. A missing file reads as empty data.
    Loaded(Result<Saved, String>),
    SaveFinished(Result<(), String>),
    DescriptionChanged(String),
    /// Picks the project of the next timer.
    ProjectPicked(Option<ProjectId>),
    StartTimer,
    StopTimer,
    Continue(EntryId),
    /// A reading asked for by [`TimetrackEffect::ReadClock`].
    ClockRead(Clock),
    /// A reading made each second while the timer runs.
    Ticked(Clock),
    Delete(EntryId),
    ProjectNameChanged(String),
    AddProject,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub enum TimetrackEffect {
    /// Answered with [`TimetrackAction::Loaded`].
    Load,
    /// Answered with [`TimetrackAction::ClockRead`].
    ReadClock,
    /// Answered with [`TimetrackAction::SaveFinished`].
    Save(Saved),
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum TimetrackSubscription {
    /// A [`TimetrackAction::Ticked`] each second.
    Tick,
    /// One [`TimetrackAction::Ticked`] once the clock reaches `at`, the end
    /// of the local day of the latest reading, then nothing. That reading is
    /// on a new day, so the next value differs and opens a new wait.
    DayEnds { at: Millis },
}

pub struct Timetrack;

impl Feature for Timetrack {
    type State = TimetrackState;
    type Action = TimetrackAction;
    type Effect = TimetrackEffect;
    type Subscription = TimetrackSubscription;

    fn update(state: &mut TimetrackState, action: TimetrackAction) -> Command<TimetrackEffect> {
        use TimetrackAction as A;
        match action {
            A::Start => Command::batch([
                Command::perform(TimetrackEffect::Load),
                Command::perform(TimetrackEffect::ReadClock),
            ]),
            A::Loaded(result) => {
                if state.storage == Storage::Loading {
                    match result {
                        Ok(saved) => state.load(saved),
                        Err(error) => state.storage = Storage::Broken(error),
                    }
                }
                Command::none()
            }
            A::SaveFinished(result) => state.save_finished(result),
            A::DescriptionChanged(description) => {
                state.draft.description = description;
                Command::none()
            }
            A::ProjectPicked(project) => {
                if project.is_none_or(|id| state.project(id).is_some()) {
                    state.draft.project = project;
                }
                Command::none()
            }
            A::ProjectNameChanged(name) => {
                state.project_name = name;
                Command::none()
            }
            A::ClockRead(clock) => state.clock_read(clock),
            A::Ticked(clock) => {
                state.clock = Some(clock);
                Command::none()
            }
            _ if !state.takes_changes() => Command::none(),
            A::StartTimer | A::StopTimer | A::Continue(_) if state.pending.is_some() => {
                Command::none()
            }
            A::StartTimer if state.timer == Timer::Idle => state.intend(Intent::Start),
            A::StopTimer if state.timer != Timer::Idle => state.intend(Intent::Stop),
            A::Continue(id) if state.entries.iter().any(|e| e.id == id) => {
                state.intend(Intent::Continue(id))
            }
            A::StartTimer | A::StopTimer | A::Continue(_) => Command::none(),
            A::Delete(id) => {
                let before = state.entries.len();
                state.entries.retain(|entry| entry.id != id);
                if state.entries.len() == before {
                    Command::none()
                } else {
                    state.changed()
                }
            }
            A::AddProject => state.add_project(),
        }
    }

    fn subscriptions(state: &TimetrackState) -> Vec<TimetrackSubscription> {
        match (&state.timer, state.clock) {
            (Timer::Running(_), _) => vec![TimetrackSubscription::Tick],
            // Nothing reads the clock while the timer is idle, so wait for
            // the day to end; today and this week depend on it.
            (Timer::Idle, Some(clock)) => vec![TimetrackSubscription::DayEnds {
                at: clock.day_ends(),
            }],
            (Timer::Idle, None) => Vec::new(),
        }
    }

    fn coalesce_key(action: &TimetrackAction) -> Option<String> {
        match action {
            // Each reading replaces the one before.
            TimetrackAction::Ticked(_) => Some("ticked".into()),
            _ => None,
        }
    }
}

/// Where the file lives: `$TIMETRACK_FILE`, else
/// `$XDG_DATA_HOME/silon-timetrack/entries.json`, else the same under
/// `$HOME/.local/share`. Empty variables count as unset.
pub fn data_file(
    timetrack_file: Option<&str>,
    xdg_data_home: Option<&str>,
    home: Option<&str>,
) -> Option<PathBuf> {
    let set = |value: Option<&str>| value.filter(|value| !value.is_empty()).map(PathBuf::from);
    if let Some(file) = set(timetrack_file) {
        return Some(file);
    }
    let data_home = set(xdg_data_home).or_else(|| Some(set(home)?.join(".local/share")))?;
    Some(data_home.join("silon-timetrack").join("entries.json"))
}

#[cfg(test)]
mod tests;

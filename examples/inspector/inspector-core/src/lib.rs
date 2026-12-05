//! Pure time-travel inspector for a running Silon app: no GPUI, no async
//! runtime, no IO. It follows the history an app serves with its
//! `introspect` feature, shows what each action changed, sends actions, and
//! turns a recorded session into a test.

pub mod diff;
pub mod export;
pub mod http;
pub mod schema;

use std::collections::BTreeMap;
use std::io::{self, Write};
use std::time::Duration;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use silon_core::{Command, Feature};

use http::{Failure, Request, encode_segment};

/// How long after an answer to ask for the next change. The first action
/// after a quiet moment shows at once, and a busy app is drawn twice a second.
pub const GAP: Duration = Duration::from_millis(500);
/// How long a request may take.
pub const TIMEOUT: Duration = Duration::from_secs(5);
/// How long a request for a change may take. The app answers it after 10
/// seconds even if nothing has changed.
pub const CHANGE_TIMEOUT: Duration = Duration::from_secs(15);
/// The first wait between attempts to connect.
pub const MIN_RETRY: Duration = Duration::from_millis(500);
/// The longest wait between attempts to connect.
pub const MAX_RETRY: Duration = Duration::from_secs(8);

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Entry {
    pub seq: u64,
    pub action: Value,
    /// The effects the action emitted. An app from before they were
    /// recorded leaves them out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effects: Option<Value>,
}

/// The history of a feature, as the app serves it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Timeline {
    /// The state before the first entry.
    pub base: Value,
    pub entries: Vec<Entry>,
    /// Actions that are no longer listed.
    pub dropped: u64,
    /// Changes with every action, also when it coalesces into the newest.
    /// Silon 0.1.0 lists none and answers a wait for a change at once, so
    /// it is asked again after each [`GAP`].
    #[serde(default)]
    pub revision: u64,
}

impl Timeline {
    /// How many actions the app has recorded since it started.
    fn recorded(&self) -> u64 {
        self.dropped + self.entries.len() as u64
    }

    /// Whether `newer` is this history some time later, not that of an app
    /// that has restarted since. Recorded actions never change, except for
    /// the newest, which others can coalesce into.
    fn continues_in(&self, newer: &Self) -> bool {
        let settled = self.entries.split_last().map_or(&[][..], |(_, rest)| rest);
        let same = |old: &Entry| {
            let new = newer.entries.iter().find(|new| new.seq == old.seq);
            new.is_none_or(|new| new == old)
        };
        newer.recorded() >= self.recorded()
            && newer.revision >= self.revision
            && settled.iter().all(same)
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FeatureInfo {
    pub name: String,
    /// An example of each action.
    pub examples: Vec<Value>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Link {
    Connecting,
    Online,
    /// What was read before stays, to look into an app that crashed.
    Offline {
        error: String,
        retry: Duration,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Selection {
    /// The newest action, whichever it is.
    Live,
    At(u64),
}

/// An action with the states around it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Moment {
    pub entry: Entry,
    pub before: Option<Value>,
    pub after: Option<Value>,
    /// Why one of the states is missing.
    pub error: Option<String>,
}

impl Moment {
    fn is_settled(&self) -> bool {
        self.error.is_some() || (self.before.is_some() && self.after.is_some())
    }
}

/// The action that made `update` panic, and the panic message.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Panicked {
    pub action: Option<Value>,
    pub message: String,
}

/// What an app left when `update` panicked, as the next run serves it.
#[derive(Deserialize)]
struct Crash {
    history: Timeline,
    panicked: Panicked,
}

/// What the app recorded before it restarted. Its states are gone with it,
/// except for the moment that had loaded.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Previous {
    pub timeline: Timeline,
    pub moment: Option<Moment>,
    /// Whether this is shown instead of what the app records now.
    pub open: bool,
    /// Why that run ended, if `update` panicked.
    pub panicked: Option<Panicked>,
}

/// How the last thing the user asked for went.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Notice {
    pub text: String,
    pub failed: bool,
}

/// What a request or a wait is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Purpose {
    Features,
    History,
    /// What the last run left when it panicked.
    Crash,
    Before,
    After,
    Dispatch,
    /// The wait before the next poll or attempt to connect.
    Pause,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct InspectorState {
    /// Host and port of the app.
    pub addr: String,
    pub link: Link,
    /// Attempts to connect that failed in a row.
    pub failures: u32,
    pub features: Vec<FeatureInfo>,
    /// The name of the feature shown.
    pub feature: Option<String>,
    pub timeline: Option<Timeline>,
    pub selection: Selection,
    /// The moment shown, until the one selected has loaded.
    pub moment: Option<Moment>,
    pub loading: Option<Moment>,
    /// The last run that recorded any action.
    pub previous: Option<Previous>,
    /// Words an action's name must contain, or must not after a `-`.
    pub filter: String,
    /// The action being written, as JSON.
    pub draft: String,
    pub notice: Option<Notice>,
    /// The requests and waits that still matter. The answer to any other is
    /// ignored, so nothing late can change what is shown.
    pub pending: BTreeMap<u64, Purpose>,
    pub next_id: u64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub enum InspectorAction {
    /// Connects to the app. Sent once when the inspector starts.
    Start,
    /// Request `id` was answered.
    Answered {
        id: u64,
        result: Result<Value, Failure>,
    },
    /// The wait `id` is over, or the time for request `id`.
    Elapsed {
        id: u64,
    },
    SelectFeature(String),
    /// Shows the action with this sequence number.
    Select(u64),
    /// Moves by this many of the listed actions, to older ones when negative.
    Step(i32),
    /// Goes back to showing the newest action.
    Follow,
    /// Shows what the app recorded before it restarted.
    OpenPrevious,
    Filter(String),
    Draft(String),
    /// Sends the action that is being written.
    SendDraft,
    /// Puts the shown action into the draft, to change it and send it again.
    EditMoment,
    /// Copies a test that replays the session up to the shown action.
    CopyTest,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub enum InspectorEffect {
    /// Sends `request` to `addr` and answers with `Answered`.
    Call {
        id: u64,
        addr: String,
        request: Request,
    },
    /// Comes back as `Elapsed`.
    Wait { id: u64, delay: Duration },
    /// Puts this text on the clipboard.
    Copy(String),
}

type InspectorCommand = Command<InspectorEffect>;

/// The variant name of an action as Serde writes enums.
pub fn action_name(action: &Value) -> &str {
    match action {
        Value::String(name) => name,
        Value::Object(fields) if fields.len() == 1 => fields.keys().next().map_or("", |k| k),
        _ => "(action)",
    }
}

/// The payload of an action, if it has one.
pub fn action_payload(action: &Value) -> Option<&Value> {
    match action {
        Value::String(_) => None,
        Value::Object(fields) if fields.len() == 1 => fields.values().next(),
        other => Some(other),
    }
}

/// Keeps the first `limit` bytes and then fails, to stop the writer early.
struct Head {
    bytes: Vec<u8>,
    limit: usize,
}

impl Write for Head {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let room = self.limit - self.bytes.len();
        if room == 0 {
            return Err(io::ErrorKind::WriteZero.into());
        }
        let taken = room.min(bytes.len());
        self.bytes.extend_from_slice(&bytes[..taken]);
        Ok(taken)
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// `value` as JSON on one line, cut after about `limit` bytes. Large values
/// cost no more than small ones.
pub fn preview(value: &Value, limit: usize) -> String {
    let mut head = Head {
        bytes: Vec::new(),
        limit,
    };
    let whole = serde_json::to_writer(&mut head, value).is_ok();
    // A cut inside a character leaves an incomplete one at the end.
    let text = match std::str::from_utf8(&head.bytes) {
        Ok(text) => text,
        Err(err) => std::str::from_utf8(&head.bytes[..err.valid_up_to()]).unwrap_or_default(),
    };
    format!("{text}{}", if whole { "" } else { "…" })
}

fn history_path(feature: &str) -> String {
    format!("/history/{}", encode_segment(feature))
}

impl InspectorState {
    pub fn new(addr: String) -> Self {
        Self {
            addr,
            link: Link::Connecting,
            failures: 0,
            features: Vec::new(),
            feature: None,
            timeline: None,
            selection: Selection::Live,
            moment: None,
            loading: None,
            previous: None,
            filter: String::new(),
            draft: String::new(),
            notice: None,
            pending: BTreeMap::new(),
            next_id: 0,
        }
    }

    /// What is shown from before the app restarted.
    pub fn opened(&self) -> Option<&Previous> {
        self.previous.as_ref().filter(|previous| previous.open)
    }

    pub fn shown_timeline(&self) -> Option<&Timeline> {
        match self.opened() {
            Some(previous) => Some(&previous.timeline),
            None => self.timeline.as_ref(),
        }
    }

    pub fn shown_moment(&self) -> Option<&Moment> {
        match self.opened() {
            Some(previous) => previous.moment.as_ref(),
            None => self.moment.as_ref(),
        }
    }

    /// The listed actions that match the filter, oldest first.
    pub fn visible(&self) -> Vec<&Entry> {
        let filter = self.filter.to_lowercase();
        let (excluded, included): (Vec<&str>, Vec<&str>) = filter
            .split_whitespace()
            .filter(|word| *word != "-")
            .partition(|word| word.starts_with('-'));
        let entries = self.shown_timeline().into_iter().flat_map(|t| &t.entries);
        entries
            .filter(|entry| {
                let name = action_name(&entry.action).to_lowercase();
                included.iter().all(|word| name.contains(word))
                    && !excluded.iter().any(|word| name.contains(&word[1..]))
            })
            .collect()
    }

    /// The selected action of those that are shown.
    pub fn selected(&self) -> Option<&Entry> {
        match self.opened() {
            Some(previous) => previous.moment.as_ref().map(|moment| &moment.entry),
            None => self.current(),
        }
    }

    /// The selected action of those the app records now.
    fn current(&self) -> Option<&Entry> {
        let entries = &self.timeline.as_ref()?.entries;
        match self.selection {
            Selection::Live => entries.last(),
            Selection::At(seq) => entries.iter().find(|entry| entry.seq == seq),
        }
    }

    /// The examples of the shown feature's actions.
    pub fn examples(&self) -> &[Value] {
        self.features
            .iter()
            .find(|info| Some(&info.name) == self.feature.as_ref())
            .map_or(&[], |info| &info.examples)
    }

    /// The action being written, or why it is not JSON.
    pub fn parsed_draft(&self) -> Result<Value, String> {
        serde_json::from_str(&self.draft).map_err(|err| format!("not valid JSON: {err}"))
    }

    fn register(&mut self, purpose: Purpose) -> u64 {
        let id = self.next_id;
        self.next_id += 1;
        self.pending.insert(id, purpose);
        id
    }

    /// Stops waiting for anything that is for one of `purposes`.
    fn forget(&mut self, purposes: &[Purpose]) {
        self.pending
            .retain(|_, purpose| !purposes.contains(purpose));
    }

    fn call(&mut self, purpose: Purpose, request: Request) -> InspectorCommand {
        self.call_within(TIMEOUT, purpose, request)
    }

    fn call_within(
        &mut self,
        limit: Duration,
        purpose: Purpose,
        request: Request,
    ) -> InspectorCommand {
        let id = self.register(purpose);
        Command::batch([
            Command::perform(InspectorEffect::Call {
                id,
                addr: self.addr.clone(),
                request,
            }),
            Command::perform(InspectorEffect::Wait { id, delay: limit }),
        ])
    }

    fn pause(&mut self, delay: Duration) -> InspectorCommand {
        let id = self.register(Purpose::Pause);
        Command::perform(InspectorEffect::Wait { id, delay })
    }

    /// Asks for the next change of the history, or for the features when
    /// none is known or the app may have changed. Replaces any poll under way.
    fn poll(&mut self) -> InspectorCommand {
        self.forget(&[Purpose::Pause, Purpose::Features, Purpose::History]);
        match &self.feature {
            Some(feature) if self.link == Link::Online => {
                let path = history_path(feature);
                match &self.timeline {
                    Some(Timeline { revision, .. }) => {
                        let request = Request::Get(format!("{path}?after={revision}"));
                        self.call_within(CHANGE_TIMEOUT, Purpose::History, request)
                    }
                    None => self.call(Purpose::History, Request::Get(path)),
                }
            }
            _ => self.call(Purpose::Features, Request::Get("/features".into())),
        }
    }

    /// Keeps what is shown and tries again, less often each time.
    fn lose(&mut self, error: String) -> InspectorCommand {
        self.pending.clear();
        self.loading = None;
        let retry = MIN_RETRY
            .saturating_mul(2_u32.saturating_pow(self.failures))
            .min(MAX_RETRY);
        self.failures = self.failures.saturating_add(1);
        self.link = Link::Offline { error, retry };
        self.pause(retry)
    }

    /// Shows feature `name` from its newest action.
    fn show(&mut self, name: Option<String>) {
        self.feature = name;
        self.timeline = None;
        self.selection = Selection::Live;
        self.moment = None;
        self.loading = None;
        self.previous = None;
        self.notice = None;
        self.draft.clear();
        self.forget(&[
            Purpose::Crash,
            Purpose::Before,
            Purpose::After,
            Purpose::Dispatch,
        ]);
    }

    fn connected(&mut self, answer: Value) -> InspectorCommand {
        #[derive(Deserialize)]
        struct Listed {
            name: String,
            schema: Value,
        }
        let listed: Vec<Listed> = match serde_json::from_value(answer) {
            Ok(listed) => listed,
            Err(err) => return self.lose(format!("not a Silon app: {err}")),
        };
        self.link = Link::Online;
        self.failures = 0;
        self.features = listed
            .into_iter()
            .map(|Listed { name, schema }| FeatureInfo {
                name,
                examples: schema::examples(&schema),
            })
            .collect();
        let known = |name: &String| self.features.iter().any(|info| info.name == *name);
        if !self.feature.as_ref().is_some_and(known) {
            let first = self.features.first().map(|info| info.name.clone());
            self.show(first);
        }
        match &self.feature {
            // Whatever there is now: the app may have restarted, and could
            // be back at the revision shown.
            Some(feature) => {
                let request = Request::Get(history_path(feature));
                self.call(Purpose::History, request)
            }
            None => self.pause(MIN_RETRY),
        }
    }

    fn updated(&mut self, answer: Value) -> InspectorCommand {
        let timeline: Timeline = match serde_json::from_value(answer) {
            Ok(timeline) => timeline,
            Err(err) => return self.lose(format!("cannot read the history: {err}")),
        };
        let old = self.timeline.take();
        let new_run = old.as_ref().is_none_or(|old| !old.continues_in(&timeline));
        let restarted = old.filter(|old| !old.continues_in(&timeline));
        self.timeline = Some(timeline);
        if let Some(old) = restarted {
            let moment = self.moment.take();
            self.loading = None;
            self.forget(&[Purpose::Before, Purpose::After]);
            self.selection = Selection::Live;
            // A run being looked at stays, and so does one before an app
            // that crashed again before any action.
            if self.opened().is_none() && !old.entries.is_empty() {
                self.previous = Some(Previous {
                    timeline: old,
                    moment,
                    open: false,
                    panicked: None,
                });
            }
        }
        if self.current().is_none() {
            self.selection = Selection::Live;
        }
        // A run that is new to the inspector may follow one that panicked.
        let crash = match (new_run, &self.feature) {
            (true, Some(feature)) => {
                let path = format!("/crash/{}", encode_segment(feature));
                self.call(Purpose::Crash, Request::Get(path))
            }
            _ => Command::none(),
        };
        let load = self.load();
        Command::batch([crash, load, self.pause(GAP)])
    }

    /// Adds what the last run left when it panicked. If that is the run
    /// seen before the restart, its history is the newer one.
    fn crashed(&mut self, answer: Value) {
        let Ok(Some(Crash { history, panicked })) = serde_json::from_value(answer) else {
            return;
        };
        match &mut self.previous {
            Some(previous) if previous.timeline.continues_in(&history) => {
                previous.timeline = history;
                previous.panicked = Some(panicked);
            }
            // Another run is being looked at.
            Some(previous) if previous.open => {}
            _ => {
                self.previous = Some(Previous {
                    timeline: history,
                    moment: None,
                    open: false,
                    panicked: Some(panicked),
                });
            }
        }
    }

    /// Loads the states around the selected action, unless they are shown
    /// or being loaded already.
    fn load(&mut self) -> InspectorCommand {
        let (Some(entry), Some(feature)) = (self.current().cloned(), self.feature.clone()) else {
            return Command::none();
        };
        let is_entry = |moment: &Option<Moment>| moment.as_ref().is_some_and(|m| m.entry == entry);
        if is_entry(&self.loading) {
            return Command::none();
        }
        self.forget(&[Purpose::Before, Purpose::After]);
        self.loading = None;
        if is_entry(&self.moment) {
            return Command::none();
        }
        let seq = entry.seq;
        let timeline = self.timeline.as_ref();
        let before = timeline
            .filter(|timeline| timeline.entries.first() == Some(&entry))
            .map(|timeline| timeline.base.clone());
        let replay = |through: u64| {
            let feature = encode_segment(&feature);
            Request::Get(format!("/replay/{feature}?through={through}"))
        };
        let first = match (&before, seq.checked_sub(1)) {
            (None, Some(previous)) => self.call(Purpose::Before, replay(previous)),
            _ => Command::none(),
        };
        self.loading = Some(Moment {
            entry,
            before,
            after: None,
            error: None,
        });
        Command::batch([first, self.call(Purpose::After, replay(seq))])
    }

    /// Takes one of the states around the selected action, and shows the
    /// action once nothing is missing.
    fn loaded(&mut self, purpose: Purpose, result: Result<Value, Failure>) {
        let Some(moment) = &mut self.loading else {
            return;
        };
        match result {
            Ok(mut replay) => {
                let state = Some(replay["state"].take());
                match purpose {
                    Purpose::Before => moment.before = state,
                    _ => moment.after = state,
                }
            }
            Err(failure) => moment.error = Some(failure.message().to_owned()),
        }
        if moment.is_settled() {
            self.moment = self.loading.take();
            self.forget(&[Purpose::Before, Purpose::After]);
        }
    }

    /// Selects and loads an action. While the app is offline only the one
    /// that is shown can be, and it must not be lost for another.
    fn select(&mut self, selection: Selection) -> InspectorCommand {
        if let Some(opened) = self.opened() {
            let moment = opened.moment.as_ref();
            let shown = moment.map(|moment| Selection::At(moment.entry.seq));
            if shown == Some(selection) {
                self.notice = None;
            } else {
                self.report(Err(
                    "The app has restarted, so this cannot be loaded.".into()
                ));
            }
            return Command::none();
        }
        let previous = std::mem::replace(&mut self.selection, selection);
        let shown = self.moment.as_ref().map(|moment| &moment.entry);
        if self.link != Link::Online && self.current() != shown {
            self.selection = previous;
            self.report(Err("The app is offline, so this cannot be loaded.".into()));
            return Command::none();
        }
        self.notice = None;
        self.load()
    }

    /// Shows what the app records now, or what it did before it restarted.
    fn open_previous(&mut self, open: bool) {
        if let Some(previous) = &mut self.previous
            && previous.open != open
        {
            previous.open = open;
            self.notice = None;
        }
    }

    fn step(&mut self, by: i32) -> InspectorCommand {
        let visible: Vec<u64> = self.visible().iter().map(|entry| entry.seq).collect();
        let (Some(last), Some(current)) = (visible.len().checked_sub(1), self.selected()) else {
            return Command::none();
        };
        // Where the selected action is, or would be if the filter let it
        // through.
        let at = visible.partition_point(|seq| *seq < current.seq);
        let hidden = visible.get(at) != Some(&current.seq);
        let by = by as isize - isize::from(hidden && by.is_positive());
        let target = at.saturating_add_signed(by).min(last);
        self.select(Selection::At(visible[target]))
    }

    fn report(&mut self, result: Result<String, String>) {
        let failed = result.is_err();
        let (Ok(text) | Err(text)) = result;
        self.notice = Some(Notice { text, failed });
    }

    fn send_draft(&mut self) -> InspectorCommand {
        let Some(feature) = &self.feature else {
            return Command::none();
        };
        let path = format!("/dispatch/{}", encode_segment(feature));
        match self.parsed_draft() {
            Ok(action) => {
                self.notice = None;
                self.call(Purpose::Dispatch, Request::Post(path, action))
            }
            Err(error) => {
                self.report(Err(error));
                Command::none()
            }
        }
    }

    /// The test for the session up to the shown action.
    fn test(&self) -> Option<String> {
        let moment = self.shown_moment()?;
        let timeline = self.shown_timeline()?;
        let shown = timeline.entries.iter().position(|e| *e == moment.entry)?;
        Some(export::test_source(
            self.feature.as_ref()?,
            &timeline.base,
            &timeline.entries[..=shown],
            moment.after.as_ref()?,
        ))
    }
}

pub struct Inspector;

impl Feature for Inspector {
    type State = InspectorState;
    type Action = InspectorAction;
    type Effect = InspectorEffect;
    type Subscription = std::convert::Infallible;

    fn update(state: &mut InspectorState, action: InspectorAction) -> InspectorCommand {
        match action {
            InspectorAction::Start => return state.poll(),
            InspectorAction::Answered { id, result } => {
                let Some(purpose) = state.pending.remove(&id) else {
                    return Command::none();
                };
                return match (purpose, result) {
                    (Purpose::Features, Ok(answer)) => state.connected(answer),
                    (Purpose::History, Ok(answer)) => state.updated(answer),
                    (Purpose::Features | Purpose::History, Err(failure)) => {
                        state.lose(failure.message().to_owned())
                    }
                    (Purpose::Crash, Ok(answer)) => {
                        state.crashed(answer);
                        Command::none()
                    }
                    // An app from before crashes were kept has no such route.
                    (Purpose::Crash, Err(_)) => Command::none(),
                    (Purpose::Before | Purpose::After, result) => {
                        state.loaded(purpose, result);
                        Command::none()
                    }
                    (Purpose::Dispatch, Ok(_)) => {
                        // The poll under way answers with what it changed.
                        state.report(Ok("Sent.".into()));
                        Command::none()
                    }
                    (Purpose::Dispatch, Err(failure)) => {
                        state.report(Err(failure.message().to_owned()));
                        Command::none()
                    }
                    (Purpose::Pause, _) => Command::none(),
                };
            }
            InspectorAction::Elapsed { id } => {
                return match state.pending.get(&id) {
                    Some(Purpose::Pause) => state.poll(),
                    Some(_) => {
                        let result = Err(Failure::Unreachable("no answer in time".into()));
                        Self::update(state, InspectorAction::Answered { id, result })
                    }
                    None => Command::none(),
                };
            }
            InspectorAction::SelectFeature(name) => {
                let known = state.features.iter().any(|info| info.name == name);
                if known && state.feature.as_ref() != Some(&name) {
                    state.show(Some(name));
                    if state.link == Link::Online {
                        return state.poll();
                    }
                }
            }
            InspectorAction::Select(seq) => {
                let mut entries = state.shown_timeline().into_iter().flat_map(|t| &t.entries);
                if entries.any(|entry| entry.seq == seq) {
                    return state.select(Selection::At(seq));
                }
            }
            InspectorAction::Step(by) => return state.step(by),
            InspectorAction::Follow => {
                state.open_previous(false);
                return state.select(Selection::Live);
            }
            InspectorAction::OpenPrevious => state.open_previous(true),
            InspectorAction::Filter(filter) => state.filter = filter,
            InspectorAction::Draft(draft) => {
                state.draft = draft;
                state.notice = None;
            }
            InspectorAction::SendDraft => return state.send_draft(),
            InspectorAction::EditMoment => {
                if let Some(moment) = state.shown_moment() {
                    state.draft = moment.entry.action.to_string();
                    state.notice = None;
                }
            }
            InspectorAction::CopyTest => match state.test() {
                Some(source) => {
                    state.report(Ok("Copied a test of the session up to this action.".into()));
                    return Command::perform(InspectorEffect::Copy(source));
                }
                None => state.report(Err("This action is not loaded any more.".into())),
            },
        }
        Command::none()
    }
}

#[cfg(test)]
mod tests;

use gpui::{App, ElementId, IntoElement, ParentElement, Pixels, Styled, Window, div};
use silon_gpui::{Dispatcher, FeatureView};
use silon_ui::components::TextInput;
use silon_ui::{
    Align, Badge, Button, ButtonVariant, Justify, List, Panel, Row, Space, Stack, Text, TextSize,
    Theme, Tone,
};
use timetrack_core::report::{ListRow, Totals, list_rows, summary};
use timetrack_core::time::{format_duration, format_time_of_day};
use timetrack_core::{
    PROJECT_COLORS, Project, ProjectId, Saving, Storage, Timer, Timetrack, TimetrackAction,
    TimetrackState,
};

type Action = TimetrackAction;

pub struct TimetrackView;

impl FeatureView<Timetrack> for TimetrackView {
    fn view(
        state: &TimetrackState,
        dispatcher: Dispatcher<Action>,
        _window: &mut Window,
        cx: &mut App,
    ) -> impl IntoElement + use<> {
        let theme = Theme::of(cx);
        // silon-ui's List gives every row the height of the first one, and
        // a day heading is lower than an entry with buttons.
        let row_height = theme.space(Space::Xxl) + theme.space(Space::Sm);

        Stack::screen()
            .padding(Space::Xl)
            .gap(Space::Lg)
            .child(header(state))
            .children(problems(state))
            .child(timer_bar(state, &dispatcher))
            .child(
                Row::new()
                    .grow()
                    .gap(Space::Lg)
                    .align(Align::Stretch)
                    .child(entries(state, &dispatcher, row_height))
                    .child(sidebar(state, &dispatcher)),
            )
    }
}

fn header(state: &TimetrackState) -> Row {
    let (status, tone) = match &state.storage {
        Storage::Loading => ("Loading", Tone::Muted),
        Storage::Ready(Saving::Idle) => ("Saved", Tone::Success),
        Storage::Ready(Saving::InFlight { .. }) => ("Saving", Tone::Accent),
        Storage::Broken(_) => ("Not saving", Tone::Danger),
    };
    Row::new()
        .justify(Justify::Between)
        .child(Text::new("Time tracker").size(TextSize::Title))
        .child(Badge::new(status).tone(tone))
}

fn problems(state: &TimetrackState) -> Vec<Text> {
    let mut problems = Vec::new();
    if let Storage::Broken(error) = &state.storage {
        problems.push(format!(
            "The saved entries could not be read, so nothing is saved until the file is fixed: {error}"
        ));
    }
    if let Some(error) = &state.save_error {
        problems.push(format!("The last save failed: {error}"));
    }
    problems
        .into_iter()
        .map(|problem| Text::new(problem).tone(Tone::Danger))
        .collect()
}

/// The theme tone of a project color.
fn project_tone(color: u8) -> Tone {
    match color % PROJECT_COLORS {
        0 => Tone::Accent,
        1 => Tone::Success,
        2 => Tone::Neutral,
        _ => Tone::Muted,
    }
}

fn project_badge(project: &Project) -> Badge {
    Badge::new(project.name.clone()).tone(project_tone(project.color))
}

fn timer_bar(state: &TimetrackState, dispatcher: &Dispatcher<Action>) -> Panel {
    let busy = state.storage == Storage::Loading || state.pending.is_some();
    let elapsed = format_duration(state.elapsed().unwrap_or_default());
    let panel = Panel::new().gap(Space::Sm);
    match &state.timer {
        Timer::Running(running) => panel.child(
            Row::new()
                .gap(Space::Md)
                .child(
                    Stack::new()
                        .grow()
                        .child(if running.description.is_empty() {
                            Text::new("(no description)").tone(Tone::Muted)
                        } else {
                            Text::new(running.description.clone())
                        }),
                )
                .children(
                    running
                        .project
                        .and_then(|id| state.project(id))
                        .map(project_badge),
                )
                .child(Text::new(elapsed).size(TextSize::Title).mono())
                .child(
                    Button::new("stop", "Stop")
                        .variant(ButtonVariant::Danger)
                        .disabled(busy)
                        .on_press(dispatcher, Action::StopTimer),
                ),
        ),
        Timer::Idle => panel
            .child(
                Row::new()
                    .gap(Space::Md)
                    .child(
                        Stack::new().grow().child(
                            TextInput::new("description", state.draft.description.clone())
                                .placeholder("What are you working on?")
                                .on_change(dispatcher.map(Action::DescriptionChanged))
                                .on_submit(dispatcher.map(|_: String| Action::StartTimer)),
                        ),
                    )
                    .child(Text::new(elapsed).size(TextSize::Title).mono())
                    .child(
                        Button::new("start", "Start")
                            .variant(ButtonVariant::Primary)
                            .disabled(busy)
                            .on_press(dispatcher, Action::StartTimer),
                    ),
            )
            .child(project_picker(state, dispatcher)),
    }
}

/// One button per project, the picked one filled. silon-ui has no select.
fn project_picker(state: &TimetrackState, dispatcher: &Dispatcher<Action>) -> Row {
    let choice = |id: ElementId, label: String, project: Option<ProjectId>| {
        Button::new(id, label)
            .variant(if state.draft.project == project {
                ButtonVariant::Primary
            } else {
                ButtonVariant::Ghost
            })
            .on_press(dispatcher, Action::ProjectPicked(project))
    };
    Row::new()
        .gap(Space::Xs)
        .child(
            Text::new("Project")
                .size(TextSize::Caption)
                .tone(Tone::Muted),
        )
        .child(choice("no-project".into(), "None".into(), None))
        .children(state.projects.iter().map(|project| {
            choice(
                ElementId::NamedInteger("project".into(), u64::from(project.id.0)),
                project.name.clone(),
                Some(project.id),
            )
        }))
}

/// A line of the entry list, owned so that the list can draw it later.
enum Line {
    Day {
        label: String,
        total: String,
    },
    Entry {
        id: u64,
        description: String,
        project: Option<Project>,
        span: String,
        duration: String,
    },
}

fn entries(state: &TimetrackState, dispatcher: &Dispatcher<Action>, row_height: Pixels) -> Stack {
    let lines: Vec<Line> = list_rows(&state.entries)
        .into_iter()
        .map(|row| match row {
            ListRow::Day { day, total } => Line::Day {
                label: day.label(),
                total: format_duration(total),
            },
            ListRow::Entry(entry) => Line::Entry {
                id: entry.id.0,
                description: entry.description.clone(),
                project: entry.project.and_then(|id| state.project(id)).cloned(),
                span: format!(
                    "{}–{}",
                    format_time_of_day(entry.start, entry.utc_offset_minutes),
                    format_time_of_day(entry.stop, entry.utc_offset_minutes)
                ),
                duration: format_duration(entry.duration()),
            },
        })
        .collect();
    let column = Stack::new().grow().gap(Space::Sm);
    if lines.is_empty() {
        return column.child(Text::new("No entries yet.").tone(Tone::Muted));
    }
    let busy = state.storage == Storage::Loading || state.pending.is_some();
    let dispatcher = dispatcher.clone();
    column.child(List::new("entries", lines.len(), move |index| {
        let line = match &lines[index] {
            Line::Day { label, total } => Row::new()
                .justify(Justify::Between)
                .child(Text::new(label.clone()).tone(Tone::Muted))
                .child(Text::new(total.clone()).tone(Tone::Muted).mono()),
            Line::Entry {
                id,
                description,
                project,
                span,
                duration,
            } => Row::new()
                .gap(Space::Md)
                .child(Stack::new().grow().child(if description.is_empty() {
                    Text::new("(no description)").tone(Tone::Muted)
                } else {
                    Text::new(description.clone())
                }))
                .children(project.as_ref().map(project_badge))
                .child(
                    Text::new(span.clone())
                        .size(TextSize::Caption)
                        .tone(Tone::Muted)
                        .mono(),
                )
                .child(Text::new(duration.clone()).mono())
                .child(
                    Button::new(ElementId::NamedInteger("continue".into(), *id), "Continue")
                        .variant(ButtonVariant::Ghost)
                        .disabled(busy)
                        .on_press(&dispatcher, Action::Continue(timetrack_core::EntryId(*id))),
                )
                .child(
                    Button::new(ElementId::NamedInteger("delete".into(), *id), "Delete")
                        .variant(ButtonVariant::Ghost)
                        .on_press(&dispatcher, Action::Delete(timetrack_core::EntryId(*id))),
                ),
        };
        div().h(row_height).flex().items_center().child(line.grow())
    }))
}

fn sidebar(state: &TimetrackState, dispatcher: &Dispatcher<Action>) -> Panel {
    let panel = Panel::sidebar().gap(Space::Md);
    let panel = match state.clock {
        Some(clock) => {
            let summary = summary(&state.entries, &state.timer, clock);
            panel
                .child(totals("Today", &summary.today, state))
                .child(totals("This week", &summary.week, state))
        }
        None => panel.child(Text::new("Reading the clock…").tone(Tone::Muted)),
    };
    panel
        .child(
            Text::new("Projects")
                .size(TextSize::Caption)
                .tone(Tone::Muted),
        )
        .child(
            Row::new()
                .gap(Space::Sm)
                .child(
                    Stack::new().grow().child(
                        TextInput::new("project-name", state.project_name.clone())
                            .placeholder("New project")
                            .on_change(dispatcher.map(Action::ProjectNameChanged))
                            .on_submit(dispatcher.map(|_: String| Action::AddProject)),
                    ),
                )
                .child(
                    Button::new("add-project", "Add")
                        .disabled(
                            state.storage == Storage::Loading
                                || state.project_name.trim().is_empty(),
                        )
                        .on_press(dispatcher, Action::AddProject),
                ),
        )
        .child(
            Row::new()
                .gap(Space::Xs)
                .children(state.projects.iter().map(project_badge)),
        )
}

fn totals(title: &str, totals: &Totals, state: &TimetrackState) -> Stack {
    Stack::new()
        .gap(Space::Xs)
        .child(
            Row::new()
                .justify(Justify::Between)
                .child(
                    Text::new(title.to_owned())
                        .size(TextSize::Caption)
                        .tone(Tone::Muted),
                )
                .child(Text::new(format_duration(totals.total)).mono()),
        )
        .children(totals.by_project.iter().map(|(project, length)| {
            let name = project.and_then(|id| state.project(id));
            Row::new()
                .justify(Justify::Between)
                .child(match name {
                    Some(project) => project_badge(project).into_any_element(),
                    None => Text::new("No project")
                        .size(TextSize::Caption)
                        .tone(Tone::Muted)
                        .into_any_element(),
                })
                .child(
                    Text::new(format_duration(*length))
                        .size(TextSize::Caption)
                        .mono(),
                )
        }))
}

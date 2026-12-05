use gpui::{App, ElementId, IntoElement, ParentElement, Window};
use inspector_core::diff::{Change, diff};
use inspector_core::{
    Inspector, InspectorAction, InspectorState, Link, Moment, Panicked, Selection, action_name,
    action_payload, preview,
};
use serde_json::Value;
use silon_gpui::{Dispatcher, FeatureView};
use silon_ui::components::TextInput;
use silon_ui::{
    Align, Badge, Button, ButtonVariant, Justify, KeyCapture, KeyPress, List, Panel, Row, Space,
    Stack, Text, TextSize, Tone,
};

/// Bytes of a value shown on one line, more than fit.
const PREVIEW: usize = 160;

/// Actions that Page Up and Page Down move by.
const PAGE: i32 = 10;

pub struct InspectorView;

impl FeatureView<Inspector> for InspectorView {
    fn view(
        state: &InspectorState,
        dispatcher: Dispatcher<InspectorAction>,
        _window: &mut Window,
        _cx: &mut App,
    ) -> impl IntoElement + use<> {
        Row::screen()
            .padding(Space::Md)
            .gap(Space::Md)
            .align(Align::Stretch)
            .child(sidebar(state, &dispatcher))
            .child(timeline(state, &dispatcher))
            .child(details(state, &dispatcher))
    }
}

fn caption(text: impl Into<String>, tone: Tone) -> Text {
    Text::new(text.into()).size(TextSize::Caption).tone(tone)
}

fn sidebar(state: &InspectorState, dispatcher: &Dispatcher<InspectorAction>) -> Panel {
    let (status, tone, problem) = match &state.link {
        Link::Connecting => ("connecting", Tone::Muted, None),
        Link::Online => ("online", Tone::Success, None),
        Link::Offline { error, retry } => {
            let again = format!("{error}. Trying again in {:.1} s.", retry.as_secs_f32());
            ("offline", Tone::Danger, Some(again))
        }
    };
    let examples: Vec<String> = state.examples().iter().map(Value::to_string).collect();
    let names: Vec<String> = state
        .examples()
        .iter()
        .map(|example| action_name(example).to_owned())
        .collect();
    Panel::sidebar()
        .child(
            Row::new()
                .justify(Justify::Between)
                .child(Text::new("Inspector").size(TextSize::Title))
                .child(Badge::new(status).tone(tone)),
        )
        .child(caption(state.addr.clone(), Tone::Muted).mono())
        .children(problem.map(|problem| caption(problem, Tone::Danger)))
        .child(
            Stack::new()
                .gap(Space::Xs)
                .children(state.features.iter().enumerate().map(|(index, info)| {
                    let shown = state.feature.as_ref() == Some(&info.name);
                    let select = InspectorAction::SelectFeature(info.name.clone());
                    let id = ElementId::NamedInteger("feature".into(), index as u64);
                    Row::new().child(
                        Button::new(id, info.name.clone())
                            .variant(if shown {
                                ButtonVariant::Secondary
                            } else {
                                ButtonVariant::Ghost
                            })
                            .grow()
                            .on_press(dispatcher, select),
                    )
                })),
        )
        .child(caption("Actions to send", Tone::Muted))
        .child(
            List::new("examples", names.len(), move |index| {
                Text::new(names[index].clone()).mono()
            })
            .on_select(dispatcher.filter_map(move |index: usize| {
                Some(InspectorAction::Draft(examples.get(index)?.clone()))
            })),
        )
}

/// The action that a key in the timeline stands for.
fn key(press: KeyPress) -> Option<InspectorAction> {
    Some(match press.key.as_str() {
        "up" => InspectorAction::Step(-1),
        "down" => InspectorAction::Step(1),
        "pageup" => InspectorAction::Step(-PAGE),
        "pagedown" => InspectorAction::Step(PAGE),
        "home" => InspectorAction::Step(i32::MIN),
        "end" => InspectorAction::Follow,
        _ => return None,
    })
}

fn timeline(state: &InspectorState, dispatcher: &Dispatcher<InspectorAction>) -> Stack {
    let visible = state.visible();
    let selected = state.selected().map(|entry| entry.seq);
    let selected = visible.iter().position(|entry| Some(entry.seq) == selected);
    let total = state.shown_timeline().map_or(0, |t| t.entries.len());
    let dropped = state.shown_timeline().map_or(0, |t| t.dropped);
    let mut count = format!("{} of {total} actions", visible.len());
    if dropped > 0 {
        count += &format!(", {dropped} older ones dropped");
    }
    let seqs: Vec<u64> = visible.iter().map(|entry| entry.seq).collect();
    let rows: Vec<(String, String, String)> = visible
        .iter()
        .map(|entry| {
            let payload = action_payload(&entry.action);
            (
                format!("{:>4}", entry.seq),
                action_name(&entry.action).to_owned(),
                payload.map_or_else(String::new, |payload| preview(payload, PREVIEW)),
            )
        })
        .collect();
    let list = List::new("timeline", rows.len(), move |index| {
        let (seq, name, payload) = rows[index].clone();
        Row::new()
            .gap(Space::Sm)
            .child(Text::new(seq).mono().tone(Tone::Muted))
            .child(Text::new(name).mono())
            .child(Text::new(payload).mono().tone(Tone::Muted))
    })
    .selected(selected)
    .on_select(
        dispatcher.filter_map(move |index: usize| Some(InspectorAction::Select(*seqs.get(index)?))),
    );

    let opened = state.opened().is_some();
    let live = state.selection == Selection::Live && !opened;
    let previous = state.previous.as_ref().map(|previous| {
        let label = match previous.panicked {
            Some(_) => "Before the panic",
            None => "Before restart",
        };
        Button::new("previous", label)
            .variant(if opened {
                ButtonVariant::Primary
            } else {
                ButtonVariant::Secondary
            })
            .on_press(dispatcher, InspectorAction::OpenPrevious)
    });
    Stack::new()
        .grow()
        .gap(Space::Sm)
        .child(
            Row::new()
                .gap(Space::Sm)
                .child(
                    Stack::new().grow().child(
                        TextInput::new("filter", state.filter.clone())
                            .placeholder("Filter by name, -word hides")
                            .on_change(dispatcher.map(InspectorAction::Filter)),
                    ),
                )
                .children(previous)
                .child(
                    Button::new("live", "Live")
                        .variant(if live {
                            ButtonVariant::Primary
                        } else {
                            ButtonVariant::Secondary
                        })
                        .on_press(dispatcher, InspectorAction::Follow),
                ),
        )
        .child(
            KeyCapture::new("timeline-keys")
                .grow()
                .autofocus()
                .on_key(dispatcher.filter_map(key))
                .child(list),
        )
        .child(caption(count, Tone::Muted))
}

fn details(state: &InspectorState, dispatcher: &Dispatcher<InspectorAction>) -> Stack {
    let notice = state.notice.as_ref().map(|notice| {
        let tone = match notice.failed {
            true => Tone::Danger,
            false => Tone::Success,
        };
        caption(notice.text.clone(), tone)
    });
    let composer = Row::new()
        .gap(Space::Sm)
        .child(
            Stack::new().grow().child(
                TextInput::new("draft", state.draft.clone())
                    .placeholder("An action as JSON")
                    .on_change(dispatcher.map(InspectorAction::Draft))
                    .on_submit(dispatcher.map(|_: String| InspectorAction::SendDraft)),
            ),
        )
        .child(
            Button::new("send", "Send")
                .variant(ButtonVariant::Primary)
                .disabled(state.draft.trim().is_empty() || state.feature.is_none())
                .on_press(dispatcher, InspectorAction::SendDraft),
        );
    let panicked = state
        .opened()
        .and_then(|previous| previous.panicked.as_ref());
    let details = Stack::new()
        .grow()
        .gap(Space::Md)
        .children(panicked.map(panic));
    let details = match state.shown_moment() {
        Some(shown) => details.children(moment(shown, dispatcher)),
        None => {
            let hint = match (state.opened(), &state.timeline) {
                (Some(_), _) => "No action had loaded before the app restarted.",
                (None, Some(_)) => "Use the app, and each action shows up here.",
                (None, None) => "Start a Silon app with its introspect feature.",
            };
            details.child(Panel::new().grow().child(Text::new(hint).tone(Tone::Muted)))
        }
    };
    details.children(notice).child(composer)
}

/// The action that made `update` panic, which is in no history.
fn panic(panicked: &Panicked) -> Panel {
    let action = panicked.action.as_ref().map_or_else(
        || "an action that cannot be shown".to_owned(),
        |a| preview(a, PREVIEW),
    );
    Panel::new()
        .gap(Space::Sm)
        .child(caption("update panicked on the next action", Tone::Danger))
        .child(Text::new(action).mono())
        .child(Text::new(panicked.message.clone()).tone(Tone::Danger))
}

fn moment(moment: &Moment, dispatcher: &Dispatcher<InspectorAction>) -> [gpui::AnyElement; 3] {
    let entry = &moment.entry;
    let title = format!("{} {}", entry.seq, action_name(&entry.action));
    let header = Row::new()
        .gap(Space::Sm)
        .justify(Justify::Between)
        .child(Text::new(title).size(TextSize::Title))
        .child(
            Row::new()
                .gap(Space::Sm)
                .child(
                    Button::new("edit", "Edit").on_press(dispatcher, InspectorAction::EditMoment),
                )
                .child(
                    Button::new("copy-test", "Copy as test")
                        .disabled(moment.after.is_none())
                        .on_press(dispatcher, InspectorAction::CopyTest),
                ),
        );
    [
        header.into_any_element(),
        changes(moment).into_any_element(),
        state_after(moment).into_any_element(),
    ]
}

fn changes(moment: &Moment) -> Panel {
    let panel = Panel::new().grow().gap(Space::Sm);
    if let Some(error) = &moment.error {
        return panel
            .child(caption("Changes", Tone::Muted))
            .child(Text::new(error.clone()).tone(Tone::Danger));
    }
    let (Some(before), Some(after)) = (&moment.before, &moment.after) else {
        return panel;
    };
    let line = |value: &Value| preview(value, PREVIEW);
    let rows: Vec<(String, Tone)> = diff(before, after)
        .into_iter()
        .map(|(path, change)| match change {
            Change::Added(new) => (format!("+ {path}: {}", line(new)), Tone::Success),
            Change::Removed(old) => (format!("- {path}: {}", line(old)), Tone::Danger),
            Change::Changed(old, new) => (
                format!("~ {path}: {} → {}", line(old), line(new)),
                Tone::Accent,
            ),
        })
        .collect();
    let title = match rows.len() {
        0 => "The state did not change".to_owned(),
        1 => "1 change".to_owned(),
        n => format!("{n} changes"),
    };
    panel
        .child(caption(title, Tone::Muted))
        .child(List::new("changes", rows.len(), move |index| {
            let (text, tone) = rows[index].clone();
            Text::new(text).mono().tone(tone)
        }))
}

fn state_after(moment: &Moment) -> Panel {
    let text = moment.after.as_ref().map_or_else(String::new, |after| {
        serde_json::to_string_pretty(after).unwrap_or_default()
    });
    let lines: Vec<String> = text.lines().map(str::to_owned).collect();
    Panel::new()
        .grow()
        .gap(Space::Sm)
        .child(caption("State after this action", Tone::Muted))
        .child(List::new("state", lines.len(), move |index| {
            Text::new(lines[index].clone()).mono()
        }))
}

//! Serves [`IntrospectionCommand`]s for a [`Store`] on the GPUI main thread.

use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};

use gpui::Context;
use silon_core::Feature;
use silon_introspect::{IntrospectionCommand, StoreHandle};
use tokio::sync::mpsc;

use crate::crash;
use crate::history::{ActionHistory, Recorded};
use crate::{AppEffectRunner, Store};

impl<F: Feature, R: AppEffectRunner<F>> Store<F, R> {
    /// Returns a handle through which introspection clients read this store's
    /// state, dispatch actions and fetch the action schema.
    ///
    /// Commands are handled on the main thread, so a dispatched action goes
    /// through [`Store::dispatch`] exactly like one sent from the UI. The
    /// handle reports an error once the store is released.
    ///
    /// From now on the store records every dispatched action, keeping the
    /// last [`HISTORY_CAPACITY`](crate::HISTORY_CAPACITY) of them, or fewer when they
    /// take more than [`HISTORY_BYTES`](crate::HISTORY_BYTES), for `GetHistory` and `Replay`.
    ///
    /// Each action is recorded with the effects it emitted, which is why they
    /// must serialize.
    ///
    /// If `update` panics, the store leaves its history and the action at
    /// [`crash_file`](crate::crash_file) before the panic goes on. The next
    /// run takes it from there and serves it as [`StoreHandle::crash`].
    pub fn attach_introspection(
        &mut self,
        name: impl Into<String>,
        cx: &mut Context<Self>,
    ) -> StoreHandle
    where
        F::Effect: serde::Serialize,
    {
        let name = name.into();
        let mut history = match self.history.take() {
            Some(history) => history,
            None => ActionHistory::new(self.state().clone()),
        };
        let crash_file = crash::crash_file(&name);
        let last_crash = crash::take(&crash_file);
        history.crash_file = Some(crash_file);
        let revisions = self.history.insert(history).revisions();
        let (tx, mut rx) = mpsc::unbounded_channel();
        cx.spawn(async move |this, cx| {
            while let Some(command) = rx.recv().await {
                if this
                    .update(cx, |store, cx| store.answer(command, cx))
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
        StoreHandle::new(name, tx, revisions).with_crash(last_crash)
    }

    /// Runs `update`. If it panics, leaves the history and `recorded` for
    /// the next run, then lets the panic go on.
    pub(crate) fn update_leaving_crash(
        &mut self,
        action: F::Action,
        recorded: Option<&Recorded>,
    ) -> Vec<F::Effect> {
        let state = &mut self.state;
        match catch_unwind(AssertUnwindSafe(|| F::update(state, action))) {
            Ok(command) => command.into_effects(),
            Err(payload) => {
                if let Some(history) = &self.history {
                    let action = recorded.and_then(Recorded::action);
                    history.leave_crash(action, &crash::message(payload.as_ref()));
                }
                resume_unwind(payload)
            }
        }
    }

    /// Leaves the history for the next run when the future of an effect
    /// panicked with `payload`.
    pub(crate) fn leave_effect_crash(&self, payload: &(dyn std::any::Any + Send)) {
        if let Some(history) = &self.history {
            let message = format!("an effect panicked: {}", crash::message(payload));
            history.leave_crash(None, &message);
        }
    }

    fn answer(&mut self, command: IntrospectionCommand, cx: &mut Context<Self>) {
        match command {
            IntrospectionCommand::GetState { reply } => {
                reply.send(self.state_json()).ok();
            }
            IntrospectionCommand::DispatchAction { action_json, reply } => {
                // The server answered 503 and stopped waiting: the client
                // was told the action failed and may send it again.
                if reply.is_closed() {
                    return;
                }
                let result = match serde_json::from_value::<F::Action>(action_json) {
                    Ok(action) => {
                        self.dispatch(action, cx);
                        self.state_json()
                    }
                    Err(err) => Err(format!("invalid action: {err}")),
                };
                reply.send(result).ok();
            }
            IntrospectionCommand::GetSchema { reply } => {
                let schema = schemars::schema_for!(F::Action);
                reply
                    .send(serde_json::to_value(schema).unwrap_or_default())
                    .ok();
            }
            IntrospectionCommand::GetHistory { reply } => {
                let history = self.history.as_ref().map(ActionHistory::to_json);
                reply.send(history.unwrap_or_default()).ok();
            }
            IntrospectionCommand::Replay { through, reply } => {
                reply.send(self.replay_json(through)).ok();
            }
            IntrospectionCommand::Ping { reply } => {
                reply.send(()).ok();
            }
        }
    }

    fn replay_json(&self, through: Option<u64>) -> Result<serde_json::Value, String> {
        let history = self
            .history
            .as_ref()
            .ok_or("introspection is not attached")?;
        let replayed = serde_json::to_value(history.replay(through)?)
            .map_err(|err| format!("cannot serialize state: {err}"))?;
        let current = self.state_json()?;
        Ok(serde_json::json!({
            "matches_current": replayed == current,
            "state": replayed,
            "through": through,
        }))
    }

    fn state_json(&self) -> Result<serde_json::Value, String> {
        serde_json::to_value(self.state()).map_err(|err| format!("cannot serialize state: {err}"))
    }
}

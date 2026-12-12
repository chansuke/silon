//! Pure, IO-free core of the Silon framework.
//!
//! A [`Feature`] describes a unidirectional loop:
//! `Action -> update -> (State, Command<Effect>) -> View`.
//! Effects are plain data; an [`EffectRunner`] living in the application
//! crate turns them into futures that may produce follow-up actions.
//! Subscriptions are plain data too: [`Feature::subscriptions`] says which
//! streams of actions should run for a state, and the runner opens them.
//! A runner speaks to a peer through a sans-IO [`Protocol`] run by
//! [`converse`], and reaches an open stream from an effect through
//! [`Mailboxes`].
//!
//! Drive any feature in a unit test without a window using [`TestHarness`]:
//!
//! ```
//! use schemars::JsonSchema;
//! use serde::{Deserialize, Serialize};
//! use silon_core::{Command, Feature, NoEffect, TestHarness};
//!
//! struct Toggle;
//!
//! #[derive(Debug, Serialize, Deserialize, JsonSchema)]
//! enum Action { Flip }
//!
//! impl Feature for Toggle {
//!     type State = bool;
//!     type Action = Action;
//!     type Effect = NoEffect;
//!     type Subscription = std::convert::Infallible;
//!
//!     fn update(on: &mut bool, Action::Flip: Action) -> Command<NoEffect> {
//!         *on = !*on;
//!         Command::none()
//!     }
//! }
//!
//! let mut harness = TestHarness::<Toggle>::new(false);
//! harness.send(Action::Flip);
//! assert!(harness.state);
//! assert!(harness.take_effects().is_empty());
//! ```

mod harness;
mod history;
mod mailbox;
pub mod protocol;
#[cfg(kani)]
mod verification;

pub use harness::TestHarness;
pub use history::{History, ReplayError};
pub use mailbox::{Mailbox, Mailboxes};
pub use protocol::{Exchange, Protocol, converse};

use futures_core::Stream;
use schemars::JsonSchema;
use serde::{Serialize, de::DeserializeOwned};
use std::fmt::Debug;
use std::future::Future;
use std::hash::Hash;
use std::pin::Pin;

/// A boxed, sendable future.
pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// A boxed, sendable stream.
pub type BoxStream<'a, T> = Pin<Box<dyn Stream<Item = T> + Send + 'a>>;

/// Side effects requested by [`Feature::update`], described as data.
#[derive(Debug, Default)]
pub enum Command<E> {
    #[default]
    None,
    Perform(E),
    Batch(Vec<Command<E>>),
}

impl<E> Command<E> {
    pub fn none() -> Self {
        Self::None
    }

    pub fn perform(effect: E) -> Self {
        Self::Perform(effect)
    }

    pub fn batch(cmds: impl IntoIterator<Item = Command<E>>) -> Self {
        Self::Batch(cmds.into_iter().collect())
    }

    /// Flattens the command tree into effects, in declaration order.
    pub fn into_effects(self) -> Vec<E> {
        let mut effects = Vec::new();
        self.collect_into(&mut effects);
        effects
    }

    fn collect_into(self, effects: &mut Vec<E>) {
        match self {
            Self::None => {}
            Self::Perform(effect) => effects.push(effect),
            Self::Batch(cmds) => {
                for cmd in cmds {
                    cmd.collect_into(effects);
                }
            }
        }
    }
}

/// A unit of pure business logic.
pub trait Feature: 'static {
    type State: Clone + Debug + Serialize + DeserializeOwned + 'static;
    type Action: Debug + Serialize + DeserializeOwned + JsonSchema + Send + 'static;
    type Effect: Debug + Send + 'static;
    /// A stream of actions the feature listens to, described as data. Two
    /// equal values are the same stream.
    type Subscription: Debug + Clone + Eq + Hash + Send + 'static;

    /// Applies `action` to `state`. Must be pure and deterministic.
    fn update(state: &mut Self::State, action: Self::Action) -> Command<Self::Effect>;

    /// The subscriptions that should run while the feature is in `state`.
    /// Must be pure and deterministic, like [`update`](Self::update).
    fn subscriptions(_state: &Self::State) -> Vec<Self::Subscription> {
        Vec::new()
    }

    /// Names what `action` overwrites, so that a run of actions with the
    /// same key takes one history entry, the last one. For frequent actions
    /// such as screen updates. Applying two such actions in a row must give
    /// the same state as applying only the second.
    fn coalesce_key(_action: &Self::Action) -> Option<String> {
        None
    }
}

/// Executes the effects of a [`Feature`], optionally yielding a follow-up
/// action, and opens the streams behind its subscriptions.
pub trait EffectRunner<F: Feature>: 'static {
    fn run(&self, effect: F::Effect) -> BoxFuture<'static, Option<F::Action>>;

    /// Opens the stream of actions for `subscription`. The store polls it
    /// until the state stops asking for `subscription` and drops it then.
    /// A stream that ends is not reopened while the state still asks for it.
    fn subscribe(&self, subscription: F::Subscription) -> BoxStream<'static, F::Action>;
}

/// The `Effect` of a feature that has none. Unlike
/// [`Infallible`](std::convert::Infallible) it serializes, so the history of
/// such a feature can record that each action emitted nothing.
#[derive(Debug, Serialize)]
pub enum NoEffect {}

/// The runner for features without effects or subscriptions, i.e. whose
/// `Effect` is [`NoEffect`] and whose `Subscription` is
/// [`Infallible`](std::convert::Infallible).
pub struct NoEffects;

impl<F> EffectRunner<F> for NoEffects
where
    F: Feature<Effect = NoEffect, Subscription = std::convert::Infallible>,
{
    fn run(&self, effect: NoEffect) -> BoxFuture<'static, Option<F::Action>> {
        match effect {}
    }

    fn subscribe(&self, subscription: std::convert::Infallible) -> BoxStream<'static, F::Action> {
        match subscription {}
    }
}

#[cfg(test)]
mod tests {
    use super::{Command, Feature};

    struct Nothing;

    impl Feature for Nothing {
        type State = ();
        type Action = ();
        type Effect = ();
        type Subscription = ();

        fn update((): &mut (), (): ()) -> Command<()> {
            Command::none()
        }
    }

    #[test]
    fn actions_do_not_coalesce_unless_the_feature_says_so() {
        assert_eq!(Nothing::coalesce_key(&()), None);
    }

    #[test]
    fn into_effects_flattens_nested_batches_in_order() {
        let cmd = Command::batch([
            Command::perform(1),
            Command::none(),
            Command::batch([Command::perform(2), Command::perform(3)]),
            Command::perform(4),
        ]);

        assert_eq!(cmd.into_effects(), vec![1, 2, 3, 4]);
    }

    #[test]
    fn none_yields_no_effects() {
        assert!(Command::<i32>::none().into_effects().is_empty());
        assert!(Command::<i32>::default().into_effects().is_empty());
    }
}

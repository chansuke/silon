//! GPUI bridge for Silon.
//!
//! [`Store`] owns a feature's state, runs `update` on every dispatched action,
//! notifies observers, executes the resulting effects and runs the
//! subscriptions the new state asks for. [`FeatureRoot`]
//! renders a [`FeatureView`] from the store's state.

#[cfg(feature = "introspect")]
mod crash;
mod dispatcher;
#[cfg(feature = "introspect")]
mod history;
#[cfg(feature = "introspect")]
mod introspect;
mod root;
mod runner;
mod store;
mod window;

pub use dispatcher::Dispatcher;
pub use root::{FeatureRoot, FeatureView};
pub use runner::AppEffectRunner;
pub use store::Store;
pub use window::WindowSlot;

#[cfg(feature = "introspect")]
pub use crash::crash_file;
#[cfg(feature = "introspect")]
pub use history::{HISTORY_BYTES, HISTORY_CAPACITY};
pub use silon_core::{Command, EffectRunner, Feature};
#[cfg(feature = "introspect")]
pub use silon_introspect::{IntrospectionRegistry, StoreHandle};

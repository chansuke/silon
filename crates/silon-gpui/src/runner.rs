use gpui::App;
use silon_core::{BoxFuture, BoxStream, EffectRunner, Feature};

/// An [`EffectRunner`] whose effects can use the app, for example to write
/// to the clipboard.
///
/// Every [`EffectRunner`] is one already. Implement this trait instead, not
/// as well, when an effect needs the app: one `match` then handles every
/// effect, and the compiler finds the ones left out.
pub trait AppEffectRunner<F: Feature>: 'static {
    /// Called on the main thread, so it must be quick. The future it
    /// returns runs in the background, as for [`EffectRunner::run`].
    fn run(&self, effect: F::Effect, cx: &mut App) -> BoxFuture<'static, Option<F::Action>>;

    /// See [`EffectRunner::subscribe`].
    fn subscribe(&self, subscription: F::Subscription) -> BoxStream<'static, F::Action>;
}

impl<F: Feature, R: EffectRunner<F>> AppEffectRunner<F> for R {
    fn run(&self, effect: F::Effect, _cx: &mut App) -> BoxFuture<'static, Option<F::Action>> {
        EffectRunner::run(self, effect)
    }

    fn subscribe(&self, subscription: F::Subscription) -> BoxStream<'static, F::Action> {
        EffectRunner::subscribe(self, subscription)
    }
}

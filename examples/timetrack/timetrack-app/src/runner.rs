use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use silon_core::{BoxFuture, BoxStream, EffectRunner};
use smol::stream::StreamExt;
use timetrack_core::{
    Clock, Millis, Timetrack, TimetrackAction, TimetrackEffect, TimetrackSubscription,
};

use crate::file;

/// Reads the clock and the file for the tracker. What the readings mean
/// lives in `timetrack_core`.
pub struct TimetrackRunner {
    /// Where the entries are kept, if there is such a place.
    file: Arc<Option<PathBuf>>,
}

impl TimetrackRunner {
    pub fn new(file: Option<PathBuf>) -> Self {
        Self {
            file: Arc::new(file),
        }
    }
}

/// The local wall clock now.
fn read_clock() -> Clock {
    let now = jiff::ZonedDateTime::now();
    Clock {
        now: Millis(now.timestamp().as_millisecond()),
        utc_offset_minutes: now.offset().seconds() / 60,
    }
}

impl EffectRunner<Timetrack> for TimetrackRunner {
    fn run(&self, effect: TimetrackEffect) -> BoxFuture<'static, Option<TimetrackAction>> {
        let path = Arc::clone(&self.file);
        match effect {
            TimetrackEffect::ReadClock => {
                let clock = read_clock();
                Box::pin(async move { Some(TimetrackAction::ClockRead(clock)) })
            }
            TimetrackEffect::Load => Box::pin(async move {
                let loaded = smol::unblock(move || file::load(path.as_deref())).await;
                Some(TimetrackAction::Loaded(loaded))
            }),
            // The core keeps one save in flight at a time, so saves cannot
            // land out of order.
            TimetrackEffect::Save(saved) => Box::pin(async move {
                let saved = smol::unblock(move || file::save(path.as_deref(), &saved)).await;
                Some(TimetrackAction::SaveFinished(saved))
            }),
        }
    }

    fn subscribe(
        &self,
        subscription: TimetrackSubscription,
    ) -> BoxStream<'static, TimetrackAction> {
        match subscription {
            TimetrackSubscription::Tick => Box::pin(
                smol::Timer::interval(Duration::from_secs(1))
                    .map(|_| TimetrackAction::Ticked(read_clock())),
            ),
            TimetrackSubscription::DayEnds { at } => {
                Box::pin(smol::stream::once_future(async move {
                    // The timer runs on the monotonic clock, which can drift
                    // from the wall clock, so sleep again until the wall
                    // clock has reached `at`.
                    loop {
                        let clock = read_clock();
                        if clock.now >= at {
                            return TimetrackAction::Ticked(clock);
                        }
                        let left = clock.now.until(at).0.unsigned_abs();
                        smol::Timer::after(Duration::from_millis(left)).await;
                    }
                }))
            }
        }
    }
}

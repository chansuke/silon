//! Instants, local days and their text, computed without a clock or a time
//! zone database: every instant comes with the UTC offset it was read at.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

pub const SECOND: i64 = 1000;
pub const MINUTE: i64 = 60 * SECOND;
pub const HOUR: i64 = 60 * MINUTE;
pub const DAY: i64 = 24 * HOUR;

/// Milliseconds since the Unix epoch, or a length of time in milliseconds.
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
pub struct Millis(pub i64);

impl Millis {
    /// The time from `self` to `later`, or zero if `later` is earlier.
    pub fn until(self, later: Millis) -> Millis {
        Millis((later.0 - self.0).max(0))
    }
}

/// A reading of the wall clock, made by the runner.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Clock {
    pub now: Millis,
    /// Local time minus UTC at `now`.
    pub utc_offset_minutes: i32,
}

impl Clock {
    /// The instant the local day of this reading ends: the next local
    /// midnight at this reading's offset.
    ///
    /// A change of offset before then (daylight saving time) moves the real
    /// midnight by the size of the change; this instant does not follow it.
    pub fn day_ends(self) -> Millis {
        let next = Day::of(self.now, self.utc_offset_minutes).0 + 1;
        Millis(next * DAY - i64::from(self.utc_offset_minutes) * MINUTE)
    }
}

/// A local calendar day, counted in days since 1970-01-01.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct Day(pub i64);

impl Day {
    /// The local day that contains `at` for a clock `utc_offset_minutes`
    /// ahead of UTC.
    pub fn of(at: Millis, utc_offset_minutes: i32) -> Day {
        Day(local(at, utc_offset_minutes).div_euclid(DAY))
    }

    /// The Monday that starts the week of this day.
    pub fn week_start(self) -> Day {
        Day(self.0 - self.weekday())
    }

    /// Monday is 0, Sunday is 6.
    fn weekday(self) -> i64 {
        // 1970-01-01 was a Thursday.
        (self.0 + 3).rem_euclid(7)
    }

    /// Year, month (1-12) and day of the month, in the proleptic Gregorian
    /// calendar.
    pub fn date(self) -> (i64, u32, u32) {
        // Howard Hinnant's `civil_from_days`.
        let z = self.0 + 719_468;
        let era = z.div_euclid(146_097);
        let doe = z.rem_euclid(146_097);
        let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
        let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
        let mp = (5 * doy + 2) / 153;
        let day = doy - (153 * mp + 2) / 5 + 1;
        let month = if mp < 10 { mp + 3 } else { mp - 9 };
        let year = yoe + era * 400 + i64::from(month <= 2);
        (year, month as u32, day as u32)
    }

    /// Such as `Sun 2026-12-06`.
    pub fn label(self) -> String {
        const NAMES: [&str; 7] = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];
        let (year, month, day) = self.date();
        let name = NAMES[self.weekday() as usize];
        format!("{name} {year:04}-{month:02}-{day:02}")
    }
}

/// Milliseconds since the epoch on a clock `utc_offset_minutes` ahead.
fn local(at: Millis, utc_offset_minutes: i32) -> i64 {
    at.0 + i64::from(utc_offset_minutes) * MINUTE
}

/// A length of time as `h:mm:ss`, rounded down to the second. Hours go past
/// 24; a negative length reads as zero.
pub fn format_duration(length: Millis) -> String {
    let seconds = length.0.max(0) / SECOND;
    format!(
        "{}:{:02}:{:02}",
        seconds / 3600,
        seconds / 60 % 60,
        seconds % 60
    )
}

/// The local time of day of `at` as `hh:mm`.
pub fn format_time_of_day(at: Millis, utc_offset_minutes: i32) -> String {
    let minutes = local(at, utc_offset_minutes).rem_euclid(DAY) / MINUTE;
    format!("{:02}:{:02}", minutes / 60, minutes % 60)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn durations_read_as_hours_minutes_and_seconds() {
        assert_eq!(format_duration(Millis(0)), "0:00:00");
        assert_eq!(format_duration(Millis(59_999)), "0:00:59");
        assert_eq!(format_duration(Millis(61 * MINUTE + SECOND)), "1:01:01");
        assert_eq!(
            format_duration(Millis(27 * HOUR + 3 * MINUTE + 9 * SECOND)),
            "27:03:09"
        );
        assert_eq!(format_duration(Millis(-5 * SECOND)), "0:00:00");
    }

    #[test]
    fn until_never_goes_below_zero() {
        assert_eq!(Millis(1000).until(Millis(4500)), Millis(3500));
        assert_eq!(Millis(4500).until(Millis(1000)), Millis(0));
    }

    #[test]
    fn a_day_follows_the_offset_of_the_reading() {
        assert_eq!(Day::of(Millis(0), 0), Day(0));
        assert_eq!(Day::of(Millis(-1), 0), Day(-1));
        assert_eq!(Day::of(Millis(DAY - 1), 0), Day(0));
        // 15:00 UTC is midnight in UTC+9 and still the same day in UTC-5.
        assert_eq!(Day::of(Millis(15 * HOUR), 9 * 60), Day(1));
        assert_eq!(Day::of(Millis(15 * HOUR - 1), 9 * 60), Day(0));
        assert_eq!(Day::of(Millis(3 * HOUR), -5 * 60), Day(-1));
    }

    fn reading(now: i64, utc_offset_minutes: i32) -> Clock {
        Clock {
            now: Millis(now),
            utc_offset_minutes,
        }
    }

    #[test]
    fn the_day_of_a_reading_ends_at_the_next_local_midnight() {
        assert_eq!(reading(0, 0).day_ends(), Millis(DAY));
        assert_eq!(reading(DAY - 1, 0).day_ends(), Millis(DAY));
        // Midnight itself starts the day that ends next.
        assert_eq!(reading(DAY, 0).day_ends(), Millis(2 * DAY));
        assert_eq!(reading(-1, 0).day_ends(), Millis(0));
    }

    #[test]
    fn local_midnight_follows_a_positive_offset() {
        // 14:59 UTC is 23:59 in UTC+9; its midnight is 15:00 UTC.
        assert_eq!(
            reading(15 * HOUR - MINUTE, 9 * 60).day_ends(),
            Millis(15 * HOUR)
        );
        // 15:00 UTC is already the next day there.
        assert_eq!(
            reading(15 * HOUR, 9 * 60).day_ends(),
            Millis(DAY + 15 * HOUR)
        );
    }

    #[test]
    fn local_midnight_follows_a_negative_offset() {
        // 03:00 UTC is 22:00 the day before in UTC-5; midnight is 05:00 UTC.
        assert_eq!(reading(3 * HOUR, -5 * 60).day_ends(), Millis(5 * HOUR));
        assert_eq!(
            reading(5 * HOUR, -5 * 60).day_ends(),
            Millis(DAY + 5 * HOUR)
        );
        // Half-hour offsets too: midnight in UTC-01:30 is 01:30 UTC.
        assert_eq!(reading(0, -90).day_ends(), Millis(HOUR + 30 * MINUTE));
    }

    #[test]
    fn days_have_calendar_dates() {
        assert_eq!(Day(0).date(), (1970, 1, 1));
        assert_eq!(Day(-3).date(), (1969, 12, 29));
        assert_eq!(Day(19_782).date(), (2024, 2, 29));
        assert_eq!(Day(20_793).date(), (2026, 12, 6));
        assert_eq!(Day(-719_468).date(), (0, 3, 1));
        assert_eq!(Day(-719_469).date(), (0, 2, 29));
        // 2100 is not a leap year; 2400 is.
        assert_eq!(Day(47_540).date(), (2100, 2, 28));
        assert_eq!(Day(47_541).date(), (2100, 3, 1));
        assert_eq!(Day(157_053).date(), (2399, 12, 31));
        assert_eq!(Day(157_113).date(), (2400, 2, 29));
    }

    #[test]
    fn days_are_labelled_with_their_weekday() {
        assert_eq!(Day(0).label(), "Thu 1970-01-01");
        assert_eq!(Day(20_793).label(), "Sun 2026-12-06");
        assert_eq!(Day(20_794).label(), "Mon 2026-12-07");
        assert_eq!(Day(-3).label(), "Mon 1969-12-29");
    }

    #[test]
    fn weeks_start_on_monday() {
        let monday = Day(20_794);
        assert_eq!(monday.week_start(), monday);
        assert_eq!(Day(20_793).week_start(), Day(20_787));
        assert_eq!(Day(20_800).week_start(), monday);
        assert_eq!(Day(20_801).week_start(), Day(20_801));
        assert_eq!(Day(0).week_start(), Day(-3));
    }

    #[test]
    fn times_of_day_are_local() {
        assert_eq!(format_time_of_day(Millis(0), 0), "00:00");
        assert_eq!(
            format_time_of_day(Millis(15 * HOUR + 7 * MINUTE), 0),
            "15:07"
        );
        assert_eq!(
            format_time_of_day(Millis(15 * HOUR + 7 * MINUTE), 9 * 60),
            "00:07"
        );
        assert_eq!(format_time_of_day(Millis(HOUR + 59 * SECOND), -90), "23:30");
    }
}

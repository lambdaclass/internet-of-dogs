//! Proleptic Gregorian calendar arithmetic on integers (no `chrono`, no
//! floating point, no allocation).
//!
//! `days_from_civil` and `civil_from_days` are Howard Hinnant's algorithms
//! (<https://howardhinnant.github.io/date_algorithms.html>), exact for every
//! date this firmware can represent (`UnixTime` is a `u32`: 1970..=2106).

use core::fmt;

use tracker_core::UnixTime;

/// Earliest UTC time accepted from the GNSS engine:
/// 2026-01-01T00:00:00Z.
///
/// Before its first fix the SIM7080G reports junk times (the 1980-01-06 GPS
/// epoch, or week-rollover dates). The firmware was written in 2026, so any
/// earlier timestamp cannot be the current time.
pub const MIN_VALID_UNIX_TIME: u32 = 1_767_225_600;

/// Seconds per day.
const SECS_PER_DAY: i64 = 86_400;

/// A calendar date and time of day, in UTC.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct CivilDateTime {
    /// Year, e.g. 2026.
    pub year: u16,
    /// Month, `1..=12`.
    pub month: u8,
    /// Day of month, `1..=31`.
    pub day: u8,
    /// Hour, `0..=23`.
    pub hour: u8,
    /// Minute, `0..=59`.
    pub minute: u8,
    /// Second, `0..=59` (leap seconds are not representable in Unix time).
    pub second: u8,
}

impl CivilDateTime {
    /// Whether every field is in range, including the day for the month
    /// (leap years included).
    #[must_use]
    pub const fn is_valid(&self) -> bool {
        self.month >= 1
            && self.month <= 12
            && self.day >= 1
            && self.day <= days_in_month(self.year, self.month)
            && self.hour <= 23
            && self.minute <= 59
            && self.second <= 59
    }

    /// Seconds since the Unix epoch, or `None` if the fields are invalid or
    /// the instant is outside `UnixTime`'s range (1970..=2106).
    #[must_use]
    pub const fn to_unix(&self) -> Option<UnixTime> {
        if !self.is_valid() {
            return None;
        }
        let days = days_from_civil(self.year as i64, self.month as i64, self.day as i64);
        let secs = days * SECS_PER_DAY
            + self.hour as i64 * 3600
            + self.minute as i64 * 60
            + self.second as i64;
        if secs < 0 || secs > u32::MAX as i64 {
            return None;
        }
        // Lossless: checked against u32::MAX above.
        Some(UnixTime::from_secs(secs as u32))
    }

    /// The calendar date and time of `time`.
    #[must_use]
    pub const fn from_unix(time: UnixTime) -> Self {
        let secs = time.as_secs() as i64;
        let days = secs / SECS_PER_DAY;
        let rem = secs % SECS_PER_DAY;
        let (year, month, day) = civil_from_days(days);
        // Lossless: u32 seconds span 1970..=2106, months 1..=12, days 1..=31,
        // and `rem` is within one day.
        Self {
            year: year as u16,
            month: month as u8,
            day: day as u8,
            hour: (rem / 3600) as u8,
            minute: (rem % 3600 / 60) as u8,
            second: (rem % 60) as u8,
        }
    }
}

impl fmt::Display for CivilDateTime {
    /// RFC 3339 in UTC: `YYYY-MM-DDTHH:MM:SSZ`, the timestamp format of the
    /// backend protocol.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}Z",
            self.year, self.month, self.day, self.hour, self.minute, self.second
        )
    }
}

/// Whether `year` is a Gregorian leap year.
#[must_use]
pub const fn is_leap_year(year: u16) -> bool {
    (year.is_multiple_of(4) && !year.is_multiple_of(100)) || year.is_multiple_of(400)
}

/// Days in `month` (`1..=12`) of `year`; 0 for an invalid month.
#[must_use]
pub const fn days_in_month(year: u16, month: u8) -> u8 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if is_leap_year(year) => 29,
        2 => 28,
        _ => 0,
    }
}

/// Days since 1970-01-01 of the civil date `year-month-day`
/// (Hinnant's `days_from_civil`). `month` is `1..=12`.
#[must_use]
pub const fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let y = if month <= 2 { year - 1 } else { year };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = if month > 2 { month - 3 } else { month + 9 };
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// The civil date `(year, month, day)` of `days` since 1970-01-01
/// (Hinnant's `civil_from_days`).
#[must_use]
pub const fn civil_from_days(days: i64) -> (i64, i64, i64) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + if month <= 2 { 1 } else { 0 };
    (year, month, day)
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    fn at(year: u16, month: u8, day: u8, hour: u8, minute: u8, second: u8) -> CivilDateTime {
        CivilDateTime {
            year,
            month,
            day,
            hour,
            minute,
            second,
        }
    }

    #[test]
    fn known_instants() {
        assert_eq!(
            at(1970, 1, 1, 0, 0, 0).to_unix(),
            Some(UnixTime::from_secs(0))
        );
        assert_eq!(
            at(2026, 1, 1, 0, 0, 0).to_unix(),
            Some(UnixTime::from_secs(MIN_VALID_UNIX_TIME))
        );
        assert_eq!(
            at(2026, 12, 14, 14, 30, 0).to_unix(),
            Some(UnixTime::from_secs(1_797_258_600))
        );
        assert_eq!(
            at(2106, 2, 7, 6, 28, 15).to_unix(),
            Some(UnixTime::from_secs(u32::MAX))
        );
        assert_eq!(at(2106, 2, 7, 6, 28, 16).to_unix(), None, "past u32");
        assert_eq!(at(1969, 12, 31, 23, 59, 59).to_unix(), None, "pre-epoch");
    }

    #[test]
    fn calendar_validation() {
        assert!(at(2028, 2, 29, 0, 0, 0).is_valid(), "2028 is a leap year");
        assert!(!at(2027, 2, 29, 0, 0, 0).is_valid());
        assert!(!at(2100, 2, 29, 0, 0, 0).is_valid(), "2100 is not");
        assert!(at(2000, 2, 29, 0, 0, 0).is_valid(), "2000 is");
        assert!(!at(2026, 4, 31, 0, 0, 0).is_valid());
        assert!(!at(2026, 13, 1, 0, 0, 0).is_valid());
        assert!(!at(2026, 0, 1, 0, 0, 0).is_valid());
        assert!(!at(2026, 1, 0, 0, 0, 0).is_valid());
        assert!(!at(2026, 1, 1, 24, 0, 0).is_valid());
        assert!(!at(2026, 1, 1, 0, 60, 0).is_valid());
        assert!(!at(2026, 1, 1, 0, 0, 60).is_valid());
    }

    /// Independent oracle: count days one by one.
    fn naive_days(year: u16, month: u8, day: u8) -> i64 {
        let mut days = 0_i64;
        for y in 1970..year {
            days += if is_leap_year(y) { 366 } else { 365 };
        }
        for m in 1..month {
            days += i64::from(days_in_month(year, m));
        }
        days + i64::from(day) - 1
    }

    #[test]
    fn matches_naive_day_count_on_every_day_of_four_centuries_sample() {
        for year in (1970..=2105)
            .step_by(7)
            .chain([2000, 2024, 2026, 2028, 2100])
        {
            for month in 1..=12 {
                for day in 1..=days_in_month(year, month) {
                    let days = days_from_civil(year.into(), month.into(), day.into());
                    assert_eq!(days, naive_days(year, month, day));
                    assert_eq!(
                        civil_from_days(days),
                        (year.into(), month.into(), day.into())
                    );
                }
            }
        }
    }

    proptest! {
        #[test]
        fn unix_round_trips_through_civil(secs in any::<u32>()) {
            let civil = CivilDateTime::from_unix(UnixTime::from_secs(secs));
            prop_assert!(civil.is_valid());
            prop_assert_eq!(civil.to_unix(), Some(UnixTime::from_secs(secs)));
        }
    }
}

//! The hybrid logical clock (format.md section 5).

use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// The greatest wall time allowed: 9999-12-31T23:59:59.999Z.
pub const MAX_WALL_MS: u64 = 253_402_300_799_999;

/// A hybrid logical clock value: wall time in milliseconds since the Unix epoch (UTC) and a
/// counter. Ordered by wall time, then by counter (the derived `Ord` follows field order).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub struct Hlc {
    pub wall_ms: u64,
    pub counter: u32,
}

/// Why a string is not a valid HLC.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("invalid HLC {0:?}")]
pub struct HlcParseError(pub String);

/// An HLC whose wall time or counter is out of range (format.md section 5).
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("HLC out of range: wall {wall_ms} ms, counter {counter}")]
pub struct HlcRangeError {
    pub wall_ms: i128,
    pub counter: i128,
}

impl Hlc {
    pub const fn new(wall_ms: u64, counter: u32) -> Self {
        Self { wall_ms, counter }
    }

    /// Builds an HLC, checking the ranges of section 5: `wall_ms` from 0 (1970-01-01) to
    /// [`MAX_WALL_MS`] (9999-12-31), `counter` from 0 to 2^32 − 1.
    pub fn checked(wall_ms: i64, counter: i64) -> Result<Self, HlcRangeError> {
        let err = || HlcRangeError {
            wall_ms: wall_ms.into(),
            counter: counter.into(),
        };
        let wall = u64::try_from(wall_ms).map_err(|_| err())?;
        let counter = u32::try_from(counter).map_err(|_| err())?;
        let h = Hlc::new(wall, counter);
        if h.is_valid() { Ok(h) } else { Err(err()) }
    }

    /// Whether the wall time is in range (the counter always is).
    pub const fn is_valid(&self) -> bool {
        self.wall_ms <= MAX_WALL_MS
    }

    /// [`Hlc::next`], failing instead of leaving the range of section 5 (a clock after
    /// 9999-12-31, or the very last HLC).
    pub fn generate(last: Option<Hlc>, now_ms: u64) -> Result<Hlc, HlcRangeError> {
        let h = Hlc::next(last, now_ms);
        if h.is_valid() {
            Ok(h)
        } else {
            Err(HlcRangeError {
                wall_ms: h.wall_ms.into(),
                counter: h.counter.into(),
            })
        }
    }

    /// The generation rule: the next HLC for a replica whose greatest known HLC is `last`, when
    /// the system clock reads `now_ms`. The result is always greater than `last`.
    ///
    /// If the counter would overflow, the wall time moves forward by one millisecond instead.
    pub fn next(last: Option<Hlc>, now_ms: u64) -> Hlc {
        match last {
            Some(l) if now_ms <= l.wall_ms => match l.counter.checked_add(1) {
                Some(c) => Hlc::new(l.wall_ms, c),
                None => Hlc::new(l.wall_ms + 1, 0),
            },
            _ => Hlc::new(now_ms, 0),
        }
    }

    /// The UTC date and time of the wall part.
    pub fn datetime(&self) -> DateTime {
        DateTime::from_ms(self.wall_ms)
    }

    /// The compact form used in change file names: `YYYYMMDDTHHMMSSmmmZ-<counter>`.
    pub fn file_stamp(&self) -> String {
        let d = self.datetime();
        format!(
            "{:04}{:02}{:02}T{:02}{:02}{:02}{:03}Z-{}",
            d.year, d.month, d.day, d.hour, d.minute, d.second, d.millis, self.counter
        )
    }

    /// The month directory for a change with this HLC: `YYYY-MM`.
    pub fn month_dir(&self) -> String {
        let d = self.datetime();
        format!("{:04}-{:02}", d.year, d.month)
    }
}

impl fmt::Display for Hlc {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let d = self.datetime();
        write!(
            f,
            "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}.{:03}Z/{}",
            d.year, d.month, d.day, d.hour, d.minute, d.second, d.millis, self.counter
        )
    }
}

impl FromStr for Hlc {
    type Err = HlcParseError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let err = || HlcParseError(s.to_string());
        let (time, counter) = s.split_once('/').ok_or_else(err)?;
        let b = time.as_bytes();
        // YYYY-MM-DDTHH:MM:SS.mmmZ is exactly 24 bytes.
        if b.len() != 24
            || b[4] != b'-'
            || b[7] != b'-'
            || b[10] != b'T'
            || b[13] != b':'
            || b[16] != b':'
            || b[19] != b'.'
            || b[23] != b'Z'
        {
            return Err(err());
        }
        let num = |range: std::ops::Range<usize>| -> Result<u32, HlcParseError> {
            let part = &time[range];
            if part.bytes().all(|c| c.is_ascii_digit()) {
                part.parse().map_err(|_| err())
            } else {
                Err(err())
            }
        };
        let dt = DateTime {
            year: num(0..4)?,
            month: num(5..7)?,
            day: num(8..10)?,
            hour: num(11..13)?,
            minute: num(14..16)?,
            second: num(17..19)?,
            millis: num(20..23)?,
        };
        let wall_ms = dt.to_ms().ok_or_else(err)?;
        let counter = parse_counter(counter).ok_or_else(err)?;
        Ok(Hlc::new(wall_ms, counter))
    }
}

/// A decimal `u32` with no sign and no leading zeros ("0" itself is allowed).
fn parse_counter(s: &str) -> Option<u32> {
    if s.is_empty() || !s.bytes().all(|c| c.is_ascii_digit()) || (s.len() > 1 && s.starts_with('0'))
    {
        return None;
    }
    s.parse().ok()
}

impl Serialize for Hlc {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for Hlc {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let s = String::deserialize(deserializer)?;
        s.parse().map_err(serde::de::Error::custom)
    }
}

/// A UTC calendar date and time with millisecond precision, between year 1970 and 9999.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DateTime {
    pub year: u32,
    pub month: u32,
    pub day: u32,
    pub hour: u32,
    pub minute: u32,
    pub second: u32,
    pub millis: u32,
}

impl DateTime {
    /// Converts milliseconds since the Unix epoch. Values above [`MAX_WALL_MS`] are clamped.
    pub fn from_ms(ms: u64) -> Self {
        let ms = ms.min(MAX_WALL_MS);
        let days = (ms / 86_400_000) as i64;
        let rem = ms % 86_400_000;
        let (year, month, day) = civil_from_days(days);
        DateTime {
            year: year as u32,
            month,
            day,
            hour: (rem / 3_600_000) as u32,
            minute: (rem / 60_000 % 60) as u32,
            second: (rem / 1000 % 60) as u32,
            millis: (rem % 1000) as u32,
        }
    }

    /// Converts to milliseconds since the Unix epoch, or `None` if the date or time is invalid
    /// or outside 1970..=9999.
    pub fn to_ms(&self) -> Option<u64> {
        if !(1970..=9999).contains(&self.year)
            || !(1..=12).contains(&self.month)
            || self.hour > 23
            || self.minute > 59
            || self.second > 59
            || self.millis > 999
            || self.day < 1
            || self.day > days_in_month(self.year, self.month)
        {
            return None;
        }
        let days = days_from_civil(self.year as i64, self.month, self.day) as u64;
        Some(
            days * 86_400_000
                + self.hour as u64 * 3_600_000
                + self.minute as u64 * 60_000
                + self.second as u64 * 1000
                + self.millis as u64,
        )
    }
}

fn is_leap(year: u32) -> bool {
    (year.is_multiple_of(4) && !year.is_multiple_of(100)) || year.is_multiple_of(400)
}

fn days_in_month(year: u32, month: u32) -> u32 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if is_leap(year) => 29,
        _ => 28,
    }
}

// Howard Hinnant's algorithms (http://howardhinnant.github.io/date_algorithms.html).
fn days_from_civil(y: i64, m: u32, d: u32) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = (if y >= 0 { y } else { y - 399 }) / 400;
    let yoe = y - era * 400;
    let mp = if m > 2 { m - 3 } else { m + 9 } as i64;
    let doy = (153 * mp + 2) / 5 + d as i64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = (if z >= 0 { z } else { z - 146_096 }) / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_and_parses_the_brief_example() {
        let h: Hlc = "2026-12-20T00:01:12.004Z/3".parse().unwrap();
        assert_eq!(h.counter, 3);
        assert_eq!(h.to_string(), "2026-12-20T00:01:12.004Z/3");
        assert_eq!(h.file_stamp(), "20261220T000112004Z-3");
        assert_eq!(h.month_dir(), "2026-12");
    }

    #[test]
    fn epoch_and_limits() {
        assert_eq!(Hlc::new(0, 0).to_string(), "1970-01-01T00:00:00.000Z/0");
        assert_eq!(
            Hlc::new(MAX_WALL_MS, u32::MAX).to_string(),
            "9999-12-31T23:59:59.999Z/4294967295"
        );
        let leap: Hlc = "2024-02-29T23:59:59.999Z/0".parse().unwrap();
        assert_eq!(leap.to_string(), "2024-02-29T23:59:59.999Z/0");
    }

    #[test]
    fn rejects_malformed_text() {
        for bad in [
            "2026-12-20T00:01:12.004Z",
            "2026-12-20T00:01:12.004Z/",
            "2026-12-20T00:01:12.004Z/03",
            "2026-12-20T00:01:12.004Z/-1",
            "2026-12-20T00:01:12.004Z/4294967296",
            "2026-12-20 00:01:12.004Z/0",
            "2026-12-20T00:01:12.04Z/0",
            "2023-02-29T00:00:00.000Z/0",
            "2026-13-01T00:00:00.000Z/0",
            "1969-12-31T23:59:59.999Z/0",
            "2026-12-20T24:00:00.000Z/0",
            "2026-12-20T00:00:60.000Z/0",
            "+026-12-20T00:00:00.000Z/0",
        ] {
            assert!(bad.parse::<Hlc>().is_err(), "{bad} should be rejected");
        }
    }

    #[test]
    fn orders_numerically_not_by_text() {
        let a = Hlc::new(5, 9);
        let b = Hlc::new(5, 10);
        assert!(a < b);
        assert!(a.to_string() > b.to_string()); // "…/9" sorts after "…/10" as text
    }

    #[test]
    fn next_follows_the_generation_rule() {
        assert_eq!(Hlc::next(None, 100), Hlc::new(100, 0));
        assert_eq!(Hlc::next(Some(Hlc::new(50, 7)), 100), Hlc::new(100, 0));
        assert_eq!(Hlc::next(Some(Hlc::new(100, 7)), 100), Hlc::new(100, 8));
        assert_eq!(Hlc::next(Some(Hlc::new(200, 7)), 100), Hlc::new(200, 8));
        assert_eq!(
            Hlc::next(Some(Hlc::new(200, u32::MAX)), 100),
            Hlc::new(201, 0)
        );
    }

    #[test]
    fn checked_construction_and_generation() {
        assert_eq!(Hlc::checked(0, 0), Ok(Hlc::new(0, 0)));
        assert!(Hlc::checked(-1, 0).is_err());
        assert!(Hlc::checked(0, -1).is_err());
        assert!(Hlc::checked(0, 1 << 32).is_err());
        assert!(Hlc::checked(MAX_WALL_MS as i64 + 1, 0).is_err());
        assert!(Hlc::generate(Some(Hlc::new(MAX_WALL_MS, u32::MAX)), 0).is_err());
        assert!(Hlc::generate(None, MAX_WALL_MS + 1).is_err());
        assert_eq!(Hlc::generate(None, 5), Ok(Hlc::new(5, 0)));
    }

    #[test]
    fn round_trips_every_day_boundary_of_a_few_years() {
        for day in (0..=(366 * 3)).map(|d| 20_000 + d) {
            let ms = day as u64 * 86_400_000 + 1;
            let h = Hlc::new(ms, 0);
            assert_eq!(h.to_string().parse::<Hlc>().unwrap(), h);
        }
    }
}

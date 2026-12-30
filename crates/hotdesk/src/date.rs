//! Days in the calendar, without a time and always in UTC.

use std::{
    fmt,
    ops::Range,
    time::{SystemTime, UNIX_EPOCH},
};

/// In days since 1970
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Date(i64);

const MONTHS: [&str; 12] = [
    "January",
    "February",
    "March",
    "April",
    "May",
    "June",
    "July",
    "August",
    "September",
    "October",
    "November",
    "December",
];

/// The days of 400 years, after which everything repeats
const ERA: i64 = 146_097;
/// From the 1st of March of the year 0 to 1970
const START: i64 = 719_468;

impl Date {
    /// From a time as Nix and Debian write it, such as `20261228101112` or `20261225T143819Z`
    pub fn parse(text: &str) -> Option<Self> {
        let number = |range: Range<usize>| text.get(range)?.parse::<i64>().ok();
        let (year, month, day) = (number(0..4)?, number(4..6)?, number(6..8)?);
        if !(1..=12).contains(&month) || !(1..=31).contains(&day) {
            return None;
        }
        // Years that start in March have the additional day at the end.
        let (year, month) = if month > 2 {
            (year, month - 3)
        } else {
            (year - 1, month + 9)
        };
        let days = year * 365 + year / 4 - year / 100 + year / 400;
        Some(Self(days + (153 * month + 2) / 5 + day - 1 - START))
    }

    /// The day with this time, in seconds since 1970
    pub fn of(seconds: u64) -> Self {
        Self(i64::try_from(seconds / (24 * 3600)).unwrap_or_default())
    }

    /// How many days ago it is. Negative if it is not over yet
    pub fn age(self) -> i64 {
        let now = SystemTime::now().duration_since(UNIX_EPOCH);
        Self::of(now.map_or(0, |now| now.as_secs())).0 - self.0
    }
}

impl fmt::Display for Date {
    fn fmt(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
        let days = self.0 + START;
        let (era, day) = (days.div_euclid(ERA), days.rem_euclid(ERA));
        let year = (day - day / 1460 + day / 36_524 - day / 146_096) / 365;
        let day = day - (365 * year + year / 4 - year / 100);
        let month = (5 * day + 2) / 153;
        let day = day - (153 * month + 2) / 5 + 1;
        let (year, month) = if month < 10 {
            (year, month + 2)
        } else {
            (year + 1, month - 10)
        };
        let name = usize::try_from(month)
            .ok()
            .and_then(|month| MONTHS.get(month));
        let name = name.copied().unwrap_or_default();
        write!(formatter, "{day} {name} {}", era * 400 + year)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates_are_read_and_shown() {
        for (text, days, shown) in [
            ("19700101", 0, "1 January 1970"),
            ("20000229", 11_016, "29 February 2000"),
            ("20240301", 19_783, "1 March 2024"),
            ("20261228101112", 20_815, "28 December 2026"),
            ("20261225T143819Z", 20_812, "25 December 2026"),
            ("21000301", 47_541, "1 March 2100"),
        ] {
            let date = Date::parse(text).unwrap();
            assert_eq!((date.0, date.to_string().as_str()), (days, shown));
        }
        for days in 0..40_000 {
            // Whatever is shown has a month, and the days follow each other.
            let (one, next) = (Date(days).to_string(), Date(days + 1).to_string());
            assert!(one != next && one.split(' ').count() == 3, "{one}");
        }
        for wrong in ["", "2026", "20261301", "20260100", "abcdefgh", "2026-01-01"] {
            assert_eq!(Date::parse(wrong), None, "{wrong}");
        }
    }

    #[test]
    fn today_is_new() {
        let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
        assert_eq!(Date::of(now.as_secs()).age(), 0);
        assert_eq!(Date::of(now.as_secs() - 3 * 24 * 3600).age(), 3);
    }
}

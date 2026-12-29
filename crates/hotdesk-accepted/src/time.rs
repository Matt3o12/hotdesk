//! When the user has accepted something, as the seconds since 1970. Nobody has to know a time zone for that.

use std::time::{SystemTime, UNIX_EPOCH};

const DAY: u64 = 24 * 60 * 60;

/// The time of this computer
pub fn now() -> u64 {
    let time = SystemTime::now().duration_since(UNIX_EPOCH);
    time.unwrap_or_default().as_secs()
}

/// How long ago this was, in words. Nothing if it is in the future, because the clock was wrong at least once then.
pub fn ago(time: u64, now: u64) -> Option<String> {
    Some(match now.checked_sub(time)? / DAY {
        // It can have been yesterday.
        0 => "less than a day ago".to_owned(),
        1 => "1 day ago".to_owned(),
        days => format!("{days} days ago"),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times_are_in_words() {
        let now = 100 * DAY;
        for (time, expected) in [
            (now, Some("less than a day ago")),
            (now - DAY + 1, Some("less than a day ago")),
            (now - DAY, Some("1 day ago")),
            (now - 12 * DAY - 1, Some("12 days ago")),
            (0, Some("100 days ago")),
            (now + 1, None),
        ] {
            assert_eq!(ago(time, now).as_deref(), expected, "{time}");
        }
    }
}

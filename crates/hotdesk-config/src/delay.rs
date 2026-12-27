use std::{fmt, ops::RangeInclusive, time::Duration};

use serde::{Deserialize, Deserializer, de::Error};

/// How long a dialog waits before keys count. Without this time, whoever is typing could answer by accident, and with a
/// longer one, the dialog would be of no use.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Delay(Duration);

/// In seconds
const LIMITS: RangeInclusive<f64> = 0.2..=10.0;

impl Delay {
    pub const DEFAULT: Self = Self(Duration::from_millis(500));

    pub fn duration(self) -> Duration {
        self.0
    }
}

/// In seconds, as in a file
impl fmt::Display for Delay {
    fn fmt(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
        self.0.as_secs_f64().fmt(formatter)
    }
}

impl<'de> Deserialize<'de> for Delay {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let seconds = f64::deserialize(deserializer)?;
        if !LIMITS.contains(&seconds) {
            return Err(D::Error::custom(format!(
                "the delay can be from {} to {} seconds",
                LIMITS.start(),
                LIMITS.end()
            )));
        }
        Ok(Self(Duration::from_secs_f64(seconds)))
    }
}

#[cfg(test)]
mod tests {
    use crate::Layer;

    #[test]
    fn delays() {
        let parse = |text: &str| Layer::parse(&format!("[dialogs]\ndelay = {text}"));
        for (text, shown) in [("0.2", "0.2"), ("1.5", "1.5"), ("2", "2"), ("10", "10")] {
            let delay = parse(text).unwrap().dialogs.delay.unwrap();
            assert_eq!(delay.to_string(), shown);
        }
        for text in ["0", "0.19", "10.1", "-1", "nan", "inf"] {
            let error = format!("{:#}", parse(text).unwrap_err());
            assert!(error.contains("from 0.2 to 10 seconds"), "{error}");
        }
        assert!(parse("\"1\"").is_err());
    }
}

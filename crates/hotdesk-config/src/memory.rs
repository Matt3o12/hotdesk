use std::{fmt, num::NonZeroU64, str::FromStr};

use serde::{Deserialize, Deserializer, de::Visitor};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Memory(NonZeroU64);

impl Memory {
    /// On a computer that has enough of it
    pub(crate) const DEFAULT: Self = Self(NonZeroU64::new(4096).unwrap());

    /// Nothing if this is no memory at all
    pub(crate) fn from_mib(mib: u64) -> Option<Self> {
        NonZeroU64::new(mib).map(Self)
    }

    pub fn mib(self) -> u64 {
        self.0.get()
    }
}

impl fmt::Display for Memory {
    fn fmt(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
        let mib = self.mib();
        if mib.is_multiple_of(1024) {
            write!(formatter, "{}G", mib / 1024)
        } else {
            write!(formatter, "{mib}M")
        }
    }
}

impl FromStr for Memory {
    type Err = &'static str;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let upper = text.to_ascii_uppercase();
        let (number, mib) = if let Some(number) = upper.strip_suffix('G') {
            (number, 1024)
        } else if let Some(number) = upper.strip_suffix('M') {
            (number, 1)
        } else {
            return Err("a number with M or G at the end is needed, for example 8G");
        };
        number
            .parse::<u64>()
            .ok()
            .and_then(|number| number.checked_mul(mib))
            .and_then(NonZeroU64::new)
            .map(Self)
            .ok_or("this is not a usable amount")
    }
}

impl<'de> Deserialize<'de> for Memory {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Text;
        impl Visitor<'_> for Text {
            type Value = Memory;

            fn expecting(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
                formatter.write_str("an amount in quotes, for example \"8G\"")
            }

            fn visit_str<E: serde::de::Error>(self, text: &str) -> Result<Memory, E> {
                text.parse().map_err(E::custom)
            }
        }
        deserializer.deserialize_str(Text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes() {
        let mib = |text: &str| text.parse::<Memory>().map(Memory::mib);
        assert_eq!(mib("512M"), Ok(512));
        assert_eq!(mib("3g"), Ok(3072));
        for wrong in ["", "G", "0G", "2", "-1G", "1.5G", "99999999999999999999G"] {
            assert!(mib(wrong).is_err(), "{wrong}");
        }
        for (text, shown) in [("512M", "512M"), ("2048M", "2G"), ("1025M", "1025M")] {
            assert_eq!(text.parse::<Memory>().unwrap().to_string(), shown);
        }
    }
}

use std::fmt::{self, Display, Formatter};

use anyhow::{Result, bail};

/// A version number such as 2.1.355. It is safe as a part of a path or an address.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Version(String);

impl Version {
    pub fn parse(text: &str) -> Option<Self> {
        let is_number =
            |part: &str| (1..=9).contains(&part.len()) && part.bytes().all(|b| b.is_ascii_digit());
        let is_valid = text.split('.').count() == 3 && text.split('.').all(is_number);
        is_valid.then(|| Self(text.to_owned()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl Display for Version {
    fn fmt(&self, f: &mut Formatter) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// The vendor decides which version belongs to it at the moment.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Channel {
    Latest,
    Stable,
}

impl Channel {
    pub fn name(self) -> &'static str {
        match self {
            Self::Latest => "latest",
            Self::Stable => "stable",
        }
    }
}

/// What a user can choose
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Wanted {
    Channel(Channel),
    Exact(Version),
}

impl Display for Wanted {
    fn fmt(&self, f: &mut Formatter) -> fmt::Result {
        match self {
            Self::Channel(channel) => f.write_str(channel.name()),
            Self::Exact(version) => version.fmt(f),
        }
    }
}

impl Wanted {
    pub fn parse(text: &str) -> Result<Self> {
        Ok(match text {
            "latest" => Self::Channel(Channel::Latest),
            "stable" => Self::Channel(Channel::Stable),
            _ => match Version::parse(text) {
                Some(version) => Self::Exact(version),
                None => bail!(
                    "'{text}' is not a version of Claude Code. Possible are \"latest\", \"stable\" and numbers like \"2.1.355\""
                ),
            },
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_version_cannot_be_a_path() {
        for valid in ["2.1.355", "0.0.0", "123456789.1.1"] {
            let Wanted::Exact(version) = Wanted::parse(valid).unwrap() else {
                panic!("{valid}");
            };
            assert_eq!(version.to_string(), valid);
        }
        for invalid in [
            "",
            "2.1",
            "2.1.3.4",
            "2..3",
            "../2.1.3",
            "2.1.3/..",
            "2.1.3\n",
            "2.1.3-beta",
            "v2.1.3",
            "٢.1.3",
            "1234567890.1.1",
            "Latest",
        ] {
            assert!(Wanted::parse(invalid).is_err(), "{invalid}");
        }
    }
}

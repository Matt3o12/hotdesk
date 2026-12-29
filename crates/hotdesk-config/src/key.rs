//! Who shares a cache.

use std::{fmt, str::FromStr};

use serde::Deserialize;

use crate::is_name;

/// Sessions with the same key share a cache.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(try_from = "String")]
pub enum Key {
    /// All worktrees of a repository
    #[default]
    Repo,
    Worktree,
    /// All projects, but only with the profile that the session was started with
    Profile,
    /// All projects that use this key
    Global,
    /// The same, for a key of the user's own
    Own(String),
}

impl fmt::Display for Key {
    fn fmt(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
        formatter.write_str(match self {
            Self::Repo => ":repo",
            Self::Worktree => ":worktree",
            Self::Profile => ":profile",
            Self::Global => ":global",
            Self::Own(key) => key,
        })
    }
}

impl FromStr for Key {
    type Err = String;

    fn from_str(text: &str) -> Result<Self, String> {
        let built_in = [Self::Repo, Self::Worktree, Self::Profile, Self::Global];
        if let Some(key) = built_in.into_iter().find(|key| key.to_string() == text) {
            return Ok(key);
        }
        if is_name(text) {
            return Ok(Self::Own(text.to_owned()));
        }
        Err(format!(
            "'{text}' cannot be the key of a cache. Possible are ':repo', ':worktree', ':profile', ':global', and keys of \
             your own with letters, digits, hyphens and underscores"
        ))
    }
}

impl TryFrom<String> for Key {
    type Error = String;

    fn try_from(text: String) -> Result<Self, String> {
        text.parse()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_are_written_as_they_are_read() {
        for text in [
            ":repo",
            ":worktree",
            ":profile",
            ":global",
            "work",
            "global",
            "A_1",
        ] {
            assert_eq!(text.parse::<Key>().unwrap().to_string(), text);
        }
        for wrong in [
            "", ":", ":Repo", ":repos", "-a", "a b", "a:b", "a/b", "\u{e4}",
        ] {
            let error = wrong.parse::<Key>().unwrap_err();
            assert!(
                error.contains("':repo', ':worktree', ':profile', ':global'"),
                "{error}"
            );
        }
    }
}

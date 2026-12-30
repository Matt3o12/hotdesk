//! The commit that a flake on a server was found at, which stays until the user asks for a newer one.

use std::fmt;

use anyhow::{Context, Result, ensure};
use hotdesk_config::Choice;
use serde::{Deserialize, Serialize};

/// Nobody writes a longer address, and every hash is shorter.
const MAX_LENGTH: usize = 4096;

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

/// What the VM that has downloaded the flake says about it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Origin {
    /// The address with which Nix finds exactly this again
    resolved: String,
    /// Its hash in Git, or that of the content if it does not come from there
    commit: String,
    /// When it was changed, if the server says it, as in `2026-12-03T09:12:44Z`
    date: Option<String>,
}

impl Origin {
    /// Fails if it is damaged. Taking the newest commit instead would be a surprise.
    pub fn read(content: &[u8]) -> Result<Self> {
        let origin: Self = serde_json::from_slice(content)?;
        origin.check()?;
        Ok(origin)
    }

    pub fn write(&self) -> Result<Vec<u8>> {
        Ok(serde_json::to_vec_pretty(self)?)
    }

    /// The address goes to a VM again, and the user sees the rest.
    pub(crate) fn check(&self) -> Result<()> {
        let texts = [Some(&self.resolved), Some(&self.commit), self.date.as_ref()];
        let mut texts = texts.into_iter().flatten();
        let is_plain = |text: &String| {
            let is_visible = text.bytes().all(|byte| byte.is_ascii_graphic());
            (1..=MAX_LENGTH).contains(&text.len()) && is_visible
        };
        ensure!(
            texts.all(is_plain),
            "the commit of the flake is no plain text"
        );
        let resolved = self.resolved.parse();
        ensure!(
            matches!(resolved, Ok(Choice::Remote { name: None, .. })),
            "the flake does not come from a server"
        );
        Ok(())
    }

    pub(crate) fn resolved(&self) -> &str {
        &self.resolved
    }

    pub(crate) fn is_same_commit(&self, other: &Self) -> bool {
        self.commit == other.commit
    }

    /// What to say after a flake was prepared from this one
    pub fn news(&self, flake: &str, earlier: Option<&Self>) -> String {
        match earlier {
            Some(earlier) if self.is_same_commit(earlier) => {
                format!("the dev shell {flake} still comes from {self}")
            }
            Some(earlier) => {
                format!("the dev shell {flake} now comes from {self}. Before, it was {earlier}")
            }
            None => format!("the dev shell {flake} comes from {self}"),
        }
    }
}

/// Short, for the user
impl fmt::Display for Origin {
    fn fmt(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
        let Self { commit, date, .. } = self;
        if commit.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            write!(formatter, "commit {}", commit.get(..12).unwrap_or(commit))?;
        } else {
            write!(formatter, "the content {commit}")?;
        }
        match date.as_deref().and_then(|date| day(date).ok()) {
            Some(day) => write!(formatter, " ({day})"),
            None => Ok(()),
        }
    }
}

/// The day as somebody would write it
fn day(date: &str) -> Result<String> {
    let mut parts = date.split('T').next().unwrap_or_default().split('-');
    let mut number = || {
        anyhow::Ok(
            parts
                .next()
                .context("a part is missing")?
                .parse::<usize>()?,
        )
    };
    let (year, month, day) = (number()?, number()?, number()?);
    let month = month.checked_sub(1).and_then(|month| MONTHS.get(month));
    Ok(format!("{day} {} {year}", month.context("no such month")?))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn origin(resolved: &str, commit: &str, date: Option<&str>) -> Origin {
        Origin {
            resolved: resolved.to_owned(),
            commit: commit.to_owned(),
            date: date.map(str::to_owned),
        }
    }

    #[test]
    fn the_user_sees_what_has_changed() {
        let new = origin(
            "github:a/b/4f1c",
            "4f1c2a9e07b3d5568f0ae2c91b74d3806e5fa912",
            Some("2026-12-03T09:12:44Z"),
        );
        let old = origin("https://a/b", "sha256-abc=", None);
        assert_eq!(
            new.news("github:a/b", None),
            "the dev shell github:a/b comes from commit 4f1c2a9e07b3 (3 December 2026)"
        );
        assert!(new.news("a", Some(&new)).contains("still comes from"));
        assert_eq!(
            new.news("a", Some(&old)),
            "the dev shell a now comes from commit 4f1c2a9e07b3 (3 December 2026). Before, it was the content \
             sha256-abc="
        );
        for wrong in ["", "x", "2026-13-01", "2026-00-01"] {
            assert!(day(wrong).is_err(), "{wrong}");
        }
    }

    #[test]
    fn only_what_makes_sense_is_used_again() {
        let good = origin("github:a/b/c?narHash=sha256-x%3D", "c", None);
        assert_eq!(Origin::read(&good.write().unwrap()).unwrap(), good);
        for (resolved, commit) in [
            ("path:/nix/store/a", "a"),
            ("git+file:///a", "a"),
            ("./a", "a"),
            ("github:a/b#c", "a"),
            ("github:a/b", ""),
            ("github:a/b", "a\u{1b}[2J"),
            ("github:a/b\n", "a"),
        ] {
            let origin = origin(resolved, commit, None);
            assert!(
                Origin::read(&origin.write().unwrap()).is_err(),
                "{origin:?}"
            );
        }
        assert!(Origin::read(b"").is_err());
    }
}

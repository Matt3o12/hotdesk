//! Where an agent keeps its state.

use std::path::{Path, PathBuf};

use serde::Deserialize;

use crate::{Key, host_path::HostPath};

/// What a profile says about the state of its agent
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StateChoice {
    /// A folder of the user, which the agent on the host can also use
    Folder(PathBuf),
    /// Every session starts with a new one, which is lost at the end.
    Ephemeral,
    /// Only VMs use it. This is never a key of the user's own.
    Shared(Key),
}

/// The same as it is in the file
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(try_from = "String")]
pub enum StateText {
    Folder(HostPath),
    Ephemeral,
    Shared(Key),
}

const EPHEMERAL: &str = ":ephemeral";

impl StateText {
    pub fn resolve(&self, folder: &Path, home: &Path) -> StateChoice {
        match self {
            Self::Folder(path) => StateChoice::Folder(path.resolve(folder, home)),
            Self::Ephemeral => StateChoice::Ephemeral,
            Self::Shared(key) => StateChoice::Shared(key.clone()),
        }
    }
}

impl TryFrom<String> for StateText {
    type Error = String;

    fn try_from(text: String) -> Result<Self, String> {
        if text == EPHEMERAL {
            return Ok(Self::Ephemeral);
        }
        if !text.starts_with(':') {
            return text.try_into().map(Self::Folder);
        }
        // A key of the user's own never starts with a colon.
        text.parse().map(Self::Shared).map_err(|_| {
            format!(
                "'{text}' is unknown. Possible are ':ephemeral', ':worktree', ':repo', ':profile', ':global', and a \
                 folder. One whose name starts with a colon needs './' before it"
            )
        })
    }
}

impl StateChoice {
    /// The folder of the user, if it is one
    pub fn folder(&self) -> Option<&Path> {
        match self {
            Self::Folder(folder) => Some(folder),
            Self::Ephemeral | Self::Shared(_) => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_colon_starts_a_key() {
        let read = |text: &str| {
            let text = StateText::try_from(text.to_owned())?;
            Ok::<_, String>(text.resolve(Path::new("/config"), Path::new("/home/me")))
        };
        let folder = |path: &str| Ok(StateChoice::Folder(path.into()));
        assert_eq!(read("~/a"), folder("/home/me/a"));
        assert_eq!(read("repo"), folder("/config/repo"));
        assert_eq!(read("./:repo"), folder("/config/:repo"));
        assert_eq!(read(":ephemeral"), Ok(StateChoice::Ephemeral));
        for (text, key) in [
            (":worktree", Key::Worktree),
            (":repo", Key::Repo),
            (":profile", Key::Profile),
            (":global", Key::Global),
        ] {
            assert_eq!(read(text), Ok(StateChoice::Shared(key)));
        }
        for wrong in [":", ":a", ":Repo", ":repo/a", ":repo ", ":copy"] {
            let error = read(wrong).unwrap_err();
            assert!(error.contains("':ephemeral', ':worktree'"), "{error}");
        }
        assert!(read("").is_err());
    }
}

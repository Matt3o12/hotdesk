//! Whether the user trusts the project, which Claude asks in a VM.

use std::path::PathBuf;

use hotdesk_folders::Folders;
use hotdesk_notice::notice;
use hotdesk_repository::Repository;
use hotdesk_trust::Trusted;

use crate::settings::Settings;

pub struct Trust {
    trusted: Trusted,
    repository: PathBuf,
}

impl Trust {
    pub fn new(settings: &Settings, folders: &Folders) -> Self {
        Self {
            trusted: Trusted::new(settings.cache.join("trusted")),
            repository: main_worktree(folders),
        }
    }

    pub fn known(&self) -> hotdesk_claude::Trust<'_> {
        hotdesk_claude::Trust {
            repository: &self.repository,
            is_known: self.trusted.contains(&self.repository),
        }
    }

    /// Takes the VM's answer to Claude's question. An agent or the project's dev shell could have forged it,
    /// but not for a repository that they cannot write to.
    pub fn remember(&self, answer: &[u8]) {
        if answer.trim_ascii() == b"true"
            && let Err(error) = self.trusted.add(&self.repository)
        {
            notice(format!(
                "cannot remember that you trust the project: {error:#}"
            ));
        }
    }
}

/// Stands for all worktrees of the project's repository. Outside of Git, it is the project.
fn main_worktree(folders: &Folders) -> PathBuf {
    folders
        .repositories
        .iter()
        .find(|repository| repository.folder == folders.project)
        .map_or(folders.project.as_path(), Repository::main_worktree)
        .to_owned()
}

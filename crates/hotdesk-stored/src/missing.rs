//! What is left of projects and worktrees that no longer exist.

use std::{io::ErrorKind, path::Path};

use crate::Owner;

/// What the owner was, if it does not exist any more. That includes everything on a disk that is not
/// connected.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Missing<'a> {
    Project,
    Worktree(&'a Path),
}

impl Owner {
    pub fn missing(&self) -> Option<Missing<'_>> {
        if self.project().is_some_and(is_gone) {
            return Some(Missing::Project);
        }
        match self {
            Self::Worktree { folder, .. } if is_gone(folder) => Some(Missing::Worktree(folder)),
            _ => None,
        }
    }
}

/// Whether a folder does not exist any more. If it is there but cannot be reached, it still counts.
pub fn is_gone(folder: &Path) -> bool {
    let found = folder.symlink_metadata();
    found.is_err_and(|error| matches!(error.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_what_is_gone_is_missing() {
        let root = tempfile::tempdir().unwrap();
        let there = root.path().to_owned();
        let gone = there.join("gone");
        let worktree = |project: &Path, folder: &Path| Owner::Worktree {
            project: project.into(),
            folder: folder.into(),
            is_copied: false,
        };
        assert_eq!(Owner::Project(there.clone()).missing(), None);
        assert_eq!(worktree(&there, &there).missing(), None);
        assert_eq!(Owner::Key("gone".to_owned()).missing(), None);
        let owner = worktree(&there, &gone);
        assert_eq!(owner.missing(), Some(Missing::Worktree(&gone)));
        for owner in [Owner::Project(gone.clone()), worktree(&gone, &there)] {
            assert_eq!(owner.missing(), Some(Missing::Project));
        }
        // A folder in a file
        std::fs::write(&gone, "").unwrap();
        assert!(is_gone(&gone.join("a")));
    }
}

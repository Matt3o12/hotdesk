//! Who a disk with caches belongs to.

use std::{
    ffi::OsString,
    fs,
    os::unix::ffi::{OsStrExt, OsStringExt},
    path::{Path, PathBuf},
};

use anyhow::Result;
use sha2::{Digest, Sha256};

const KEY: &str = "key";
const PROJECT: &str = "project";
const WORKTREE: &str = "worktree";
const SERVICE: &str = "service";

/// All sessions with the same one share the disk.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum Owner {
    /// All projects that set this key
    Key(String),
    /// All worktrees of a repository. A project without Git counts as one too.
    Project(PathBuf),
    /// A single worktree
    Worktree { project: PathBuf, folder: PathBuf },
    /// What a service has stored in the VMs of a project, for all of its worktrees
    Service { project: PathBuf, name: String },
}

impl Owner {
    /// Nothing if several projects can share the disk.
    pub fn project(&self) -> Option<&Path> {
        match self {
            Self::Key(_) => None,
            Self::Project(project)
            | Self::Worktree { project, .. }
            | Self::Service { project, .. } => Some(project),
        }
    }

    /// The name of its folder. That of a project is the same as before there were others.
    pub(crate) fn id(&self) -> String {
        // No path contains a zero, so none of these can be the same as another.
        let text = match self {
            Self::Key(key) => [b"\0key\0", key.as_bytes()].concat(),
            Self::Project(project) => project.as_os_str().as_bytes().to_vec(),
            Self::Worktree { project, folder } => [
                b"\0worktree\0",
                project.as_os_str().as_bytes(),
                b"\0",
                folder.as_os_str().as_bytes(),
            ]
            .concat(),
            Self::Service { project, name } => [
                b"\0service\0",
                project.as_os_str().as_bytes(),
                b"\0",
                name.as_bytes(),
            ]
            .concat(),
        };
        format!("{:x}", Sha256::digest(text))
    }

    /// Writes it into its folder, for [`Owner::read`].
    pub(crate) fn write(&self, folder: &Path) -> Result<()> {
        match self {
            Self::Key(key) => fs::write(folder.join(KEY), key)?,
            Self::Project(project) => {
                fs::write(folder.join(PROJECT), project.as_os_str().as_bytes())?;
            }
            Self::Worktree {
                project,
                folder: worktree,
            } => {
                fs::write(folder.join(WORKTREE), worktree.as_os_str().as_bytes())?;
                fs::write(folder.join(PROJECT), project.as_os_str().as_bytes())?;
            }
            Self::Service { project, name } => {
                fs::write(folder.join(SERVICE), name)?;
                fs::write(folder.join(PROJECT), project.as_os_str().as_bytes())?;
            }
        }
        Ok(())
    }

    /// Nothing if this folder is something else.
    pub(crate) fn read(folder: &Path) -> Option<Self> {
        let path = |name: &str| {
            let content = fs::read(folder.join(name)).ok()?;
            Some(PathBuf::from(OsString::from_vec(content)))
        };
        if let Ok(key) = fs::read_to_string(folder.join(KEY)) {
            return Some(Self::Key(key));
        }
        let project = path(PROJECT)?;
        if let Ok(name) = fs::read_to_string(folder.join(SERVICE)) {
            return Some(Self::Service { project, name });
        }
        Some(match path(WORKTREE) {
            Some(folder) => Self::Worktree { project, folder },
            None => Self::Project(project),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn owners_are_told_apart_and_read_again() {
        let worktree = |project: &str, folder: &str| Owner::Worktree {
            project: project.into(),
            folder: folder.into(),
        };
        let service = |project: &str, name: &str| Owner::Service {
            project: project.into(),
            name: name.into(),
        };
        let owners = [
            Owner::Key("a".into()),
            Owner::Key(":global".into()),
            Owner::Project("a".into()),
            Owner::Project("/a".into()),
            worktree("/a", "/a"),
            worktree("/a", "/b"),
            worktree("/b", "/a"),
            service("/a", "/b"),
            service("/a", "b"),
        ];
        for (position, owner) in owners.iter().enumerate() {
            let folder = tempfile::tempdir().unwrap();
            assert_eq!(Owner::read(folder.path()), None);
            owner.write(folder.path()).unwrap();
            assert_eq!(Owner::read(folder.path()).as_ref(), Some(owner));
            let same = owners.iter().position(|other| other.id() == owner.id());
            assert_eq!(same, Some(position));
        }
    }

    #[test]
    fn caches_from_before_there_were_keys_are_found() {
        // printf /work/a | sha256sum
        let name = "d7f974724669154805c7dcd4ad9230c730b85513365eff06ffb6b8a3d9aa8a4e";
        assert_eq!(Owner::Project("/work/a".into()).id(), name);
    }
}

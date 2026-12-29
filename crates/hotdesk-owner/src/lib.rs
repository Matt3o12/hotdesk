//! Who something belongs to that hotdesk keeps between sessions, such as a disk with caches or the state of an agent.

use std::{
    ffi::OsString,
    fs,
    os::unix::ffi::{OsStrExt, OsStringExt},
    path::{Path, PathBuf},
};

use anyhow::Result;
use sha2::{Digest, Sha256};

const KEY: &str = "key";
const PROFILE: &str = "profile";
const PROJECT: &str = "project";
const WORKTREE: &str = "worktree";
/// Exists if new worktrees start with a copy
const COPIED: &str = "copied";
const SERVICE: &str = "service";

/// All sessions with the same one share it.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum Owner {
    /// All projects that set this key
    Key(String),
    /// All projects, but only with this profile
    Profile(String),
    /// All worktrees of a repository. A project without Git counts as one too.
    Project(PathBuf),
    /// A single worktree. It has a second disk for caches that new worktrees start with a copy of. That way, a copy never
    /// contains anything of the others.
    Worktree {
        project: PathBuf,
        folder: PathBuf,
        is_copied: bool,
    },
    /// What a service has stored in the VMs of a project, for all of its worktrees
    Service { project: PathBuf, name: String },
}

impl Owner {
    /// Nothing if several projects can share it.
    pub fn project(&self) -> Option<&Path> {
        match self {
            Self::Key(_) | Self::Profile(_) => None,
            Self::Project(project)
            | Self::Worktree { project, .. }
            | Self::Service { project, .. } => Some(project),
        }
    }

    /// The name of its folder with caches. That of a project is the same as before there were others.
    pub fn id(&self) -> String {
        format!("{:x}", Sha256::digest(self.text()))
    }

    /// Different for each owner
    pub fn text(&self) -> Vec<u8> {
        // No path contains a zero, so none of these can be the same as another.
        match self {
            Self::Key(key) => [b"\0key\0", key.as_bytes()].concat(),
            Self::Profile(name) => [b"\0profile\0", name.as_bytes()].concat(),
            Self::Project(project) => project.as_os_str().as_bytes().to_vec(),
            Self::Worktree {
                project,
                folder,
                is_copied,
            } => [
                if *is_copied {
                    b"\0copied worktree\0".as_slice()
                } else {
                    b"\0worktree\0"
                },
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
        }
    }

    /// Writes it into its folder, for [`Owner::read`].
    pub fn write(&self, folder: &Path) -> Result<()> {
        match self {
            Self::Key(key) => fs::write(folder.join(KEY), key)?,
            Self::Profile(name) => fs::write(folder.join(PROFILE), name)?,
            Self::Project(project) => {
                fs::write(folder.join(PROJECT), project.as_os_str().as_bytes())?;
            }
            Self::Worktree {
                project,
                folder: worktree,
                is_copied,
            } => {
                if *is_copied {
                    fs::write(folder.join(COPIED), "")?;
                }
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
    pub fn read(folder: &Path) -> Option<Self> {
        let path = |name: &str| {
            let content = fs::read(folder.join(name)).ok()?;
            Some(PathBuf::from(OsString::from_vec(content)))
        };
        if let Ok(key) = fs::read_to_string(folder.join(KEY)) {
            return Some(Self::Key(key));
        }
        if let Ok(name) = fs::read_to_string(folder.join(PROFILE)) {
            return Some(Self::Profile(name));
        }
        let project = path(PROJECT)?;
        if let Ok(name) = fs::read_to_string(folder.join(SERVICE)) {
            return Some(Self::Service { project, name });
        }
        Some(match path(WORKTREE) {
            Some(worktree) => Self::Worktree {
                project,
                folder: worktree,
                is_copied: folder.join(COPIED).exists(),
            },
            None => Self::Project(project),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn owners_are_told_apart_and_read_again() {
        let worktree = |project: &str, folder: &str, is_copied| Owner::Worktree {
            project: project.into(),
            folder: folder.into(),
            is_copied,
        };
        let service = |project: &str, name: &str| Owner::Service {
            project: project.into(),
            name: name.into(),
        };
        let owners = [
            Owner::Key("a".into()),
            Owner::Key(":global".into()),
            Owner::Profile("a".into()),
            Owner::Profile("b".into()),
            Owner::Project("a".into()),
            Owner::Project("/a".into()),
            worktree("/a", "/a", false),
            worktree("/a", "/a", true),
            worktree("/a", "/b", false),
            worktree("/b", "/a", false),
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
    fn caches_of_earlier_versions_are_found() {
        // printf /work/a | sha256sum
        let name = "d7f974724669154805c7dcd4ad9230c730b85513365eff06ffb6b8a3d9aa8a4e";
        assert_eq!(Owner::Project("/work/a".into()).id(), name);
        // printf '\0worktree\0/work/a\0/tree' | sha256sum
        let name = "5f24addb0958e179fd6e7a34658efe0c6e213b0d2047f84e5ee01c7c7eabab8b";
        let worktree = Owner::Worktree {
            project: "/work/a".into(),
            folder: "/tree".into(),
            is_copied: false,
        };
        assert_eq!(worktree.id(), name);
    }
}

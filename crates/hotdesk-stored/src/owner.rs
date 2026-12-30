//! Who something belongs to that hotdesk keeps between sessions, such as a disk with caches or the state of an agent.

use std::{
    ffi::OsString,
    fs,
    io::ErrorKind,
    os::unix::ffi::{OsStrExt, OsStringExt},
    path::{Path, PathBuf},
};

use anyhow::{Context, Result};

use crate::{VERSION, name_in};

const KEY: &str = "key";
const PROFILE: &str = "profile";
const PROJECT: &str = "project";
const WORKTREE: &str = "worktree";
/// Exists if new worktrees start with a copy
const COPIED: &str = "copied";
const SERVICE: &str = "service";
const ADDRESS: &str = "address";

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
    /// All projects with a dev shell from this address
    Address(String),
}

impl Owner {
    /// Nothing if several projects can share it.
    pub fn project(&self) -> Option<&Path> {
        match self {
            Self::Key(_) | Self::Profile(_) | Self::Address(_) => None,
            Self::Project(project)
            | Self::Worktree { project, .. }
            | Self::Service { project, .. } => Some(project),
        }
    }

    /// The name for something that belongs to it, see [`crate::name`].
    pub fn name(&self) -> String {
        self.name_in(VERSION)
    }

    /// The same for something whose format has a version of its own
    pub fn name_in(&self, version: u32) -> String {
        name_in(version, &self.text())
    }

    /// Different for each owner. That of a project is its path, and that of an address the address.
    pub fn text(&self) -> Vec<u8> {
        // No path contains a zero, and no address starts like the path of a project, so none of these can be the same as
        // another.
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
            Self::Address(address) => address.as_bytes().to_vec(),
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
            Self::Address(address) => fs::write(folder.join(ADDRESS), address)?,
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

    /// Nothing if this folder is missing, damaged or something else. Whoever looks for a certain owner has to compare the
    /// result with it. Fails if nobody can say that, because the system does not let hotdesk read a file.
    pub fn read(folder: &Path) -> Result<Option<Self>> {
        let content = |name: &str| read(&folder.join(name));
        let text = |name: &str| anyhow::Ok(content(name)?.map(String::from_utf8));
        // Something else in one of them is damage, and does not make this the folder of another owner.
        if let Some(key) = text(KEY)? {
            return Ok(key.ok().map(Self::Key));
        }
        if let Some(name) = text(PROFILE)? {
            return Ok(name.ok().map(Self::Profile));
        }
        if let Some(address) = text(ADDRESS)? {
            return Ok(address.ok().map(Self::Address));
        }
        let path = |content| PathBuf::from(OsString::from_vec(content));
        let Some(project) = content(PROJECT)?.map(path) else {
            return Ok(None);
        };
        if let Some(name) = text(SERVICE)? {
            return Ok(name.ok().map(|name| Self::Service { project, name }));
        }
        Ok(Some(match content(WORKTREE)?.map(path) {
            Some(worktree) => Self::Worktree {
                project,
                folder: worktree,
                is_copied: content(COPIED)?.is_some(),
            },
            None => Self::Project(project),
        }))
    }
}

/// Nothing if there is no such file.
fn read(file: &Path) -> Result<Option<Vec<u8>>> {
    match fs::read(file) {
        Ok(content) => Ok(Some(content)),
        Err(error)
            if matches!(
                error.kind(),
                ErrorKind::NotFound | ErrorKind::NotADirectory | ErrorKind::IsADirectory
            ) =>
        {
            Ok(None)
        }
        Err(error) => Err(error).with_context(|| format!("cannot read {}", file.display())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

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
            Owner::Address("github:a/b".into()),
        ];
        for (position, owner) in owners.iter().enumerate() {
            let folder = tempfile::tempdir().unwrap();
            assert_eq!(Owner::read(folder.path()).unwrap(), None);
            owner.write(folder.path()).unwrap();
            assert_eq!(Owner::read(folder.path()).unwrap().as_ref(), Some(owner));
            let same = owners.iter().position(|other| other.name() == owner.name());
            assert_eq!(same, Some(position));
        }
    }

    #[test]
    fn a_file_that_cannot_be_read_is_not_a_missing_one() {
        let folder = tempfile::tempdir().unwrap();
        let path = |name| folder.path().join(name);
        assert_eq!(Owner::read(&path("missing")).unwrap(), None);
        Owner::Project("/a".into()).write(folder.path()).unwrap();
        assert_eq!(Owner::read(&path(PROJECT)).unwrap(), None);
        // Fails for every user, also for root
        for name in [WORKTREE, SERVICE, PROFILE, KEY, ADDRESS] {
            symlink(name, path(name)).unwrap();
            assert!(Owner::read(folder.path()).is_err(), "{name}");
            fs::remove_file(path(name)).unwrap();
        }
        // This is damage, and not another owner.
        fs::write(path(KEY), b"\xff").unwrap();
        assert_eq!(Owner::read(folder.path()).unwrap(), None);
    }
}

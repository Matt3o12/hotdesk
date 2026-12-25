//! Remembers which projects the user trusts.
//!
//! An agent asks for this in a VM, where the answer would be lost. An agent there could also have forged
//! it, so what is stored here is only for later VMs, never for an agent on the host. A file for each
//! project contains its path. Deleting the file is enough to be asked again.

use std::{
    fs::{self, DirBuilder},
    os::unix::{ffi::OsStrExt, fs::DirBuilderExt},
    path::{Path, PathBuf},
};

use anyhow::{Context, Result};
use sha2::{Digest, Sha256};

/// The answers in one folder.
#[derive(Debug, Clone)]
pub struct Trusted {
    folder: PathBuf,
}

impl Trusted {
    /// The folder does not have to exist.
    pub fn new(folder: PathBuf) -> Self {
        Self { folder }
    }

    pub fn contains(&self, project: &Path) -> bool {
        fs::read(self.file(project)).is_ok_and(|path| path == project.as_os_str().as_bytes())
    }

    pub fn add(&self, project: &Path) -> Result<()> {
        DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&self.folder)
            .and_then(|()| fs::write(self.file(project), project.as_os_str().as_bytes()))
            .with_context(|| format!("cannot write to {}", self.folder.display()))
    }

    fn file(&self, project: &Path) -> PathBuf {
        let name = Sha256::digest(project.as_os_str().as_bytes());
        self.folder.join(format!("{name:x}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_same_project_is_trusted() {
        let folder = tempfile::tempdir().unwrap();
        let trusted = Trusted::new(folder.path().join("trusted"));
        let project = Path::new("/work/project");
        assert!(!trusted.contains(project));
        trusted.add(project).unwrap();
        trusted.add(project).unwrap();
        assert!(trusted.contains(project));
        for other in ["/work", "/work/project/sub", "/work/project2"] {
            assert!(!trusted.contains(Path::new(other)), "{other}");
        }
        fs::remove_file(trusted.file(project)).unwrap();
        assert!(!trusted.contains(project));
    }
}

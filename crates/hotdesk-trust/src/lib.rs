//! Remembers which projects the user trusts.
//!
//! An agent asks for this in a VM, where the answer would be lost. An agent there could also have forged
//! it, so what is stored here is only for later VMs, never for an agent on the host. A file for each
//! project contains its path. Deleting the file is enough to be asked again.

use std::{
    os::unix::ffi::OsStrExt,
    path::{Path, PathBuf},
};

use anyhow::Result;
use hotdesk_stored::{create_folder, name, read, write};

/// More than any path
const MAX_SIZE: u64 = 1 << 16;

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
        let path = project.as_os_str().as_bytes();
        read(&self.file(project), MAX_SIZE).is_ok_and(|found| found.as_deref() == Some(path))
    }

    pub fn add(&self, project: &Path) -> Result<()> {
        create_folder(&self.folder)?;
        write(&self.file(project), project.as_os_str().as_bytes())
    }

    fn file(&self, project: &Path) -> PathBuf {
        self.folder.join(name(project.as_os_str().as_bytes()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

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
        fs::write(trusted.file(project), "/work/other").unwrap();
        assert!(!trusted.contains(project));
        trusted.add(project).unwrap();
        assert!(trusted.contains(project));
        fs::remove_file(trusted.file(project)).unwrap();
        assert!(!trusted.contains(project));
    }
}

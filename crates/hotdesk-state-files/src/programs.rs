//! What the VM can run, as far as this is known on the host.

use std::{
    ffi::OsStr,
    path::{Path, PathBuf},
};

const PROGRAM_FOLDERS: &[&str] = &["/bin", "/sbin", "/usr/bin", "/usr/local/bin", "/usr/sbin"];

/// Programs in the VM that are found through `PATH`. If there are none, nothing is known about them,
/// and all are expected to exist.
#[derive(Debug)]
pub struct Programs(Vec<PathBuf>);

impl Programs {
    /// From a list with one path per line.
    pub fn new(list: &str) -> Self {
        Self(list.lines().map(PathBuf::from).collect())
    }

    pub fn find(&self, name: &OsStr) -> Option<&Path> {
        self.0
            .iter()
            .find(|path| path.file_name() == Some(name))
            .map(PathBuf::as_path)
    }

    pub fn has(&self, name: &OsStr) -> bool {
        self.0.is_empty() || self.find(name).is_some()
    }

    /// Whether there is a program at this path.
    pub fn contains(&self, path: &Path) -> bool {
        PROGRAM_FOLDERS
            .iter()
            .any(|folder| path.parent() == Some(Path::new(folder)))
            && (self.0.is_empty()
                || self.0.iter().any(|other| {
                    // `/bin` is a link to `/usr/bin`.
                    other == path || other.strip_prefix("/usr").ok() == path.strip_prefix("/").ok()
                }))
    }
}

/// Whether the VM can run something.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Check {
    /// As well as on the host
    Works,
    Missing,
    Unknown,
}

impl From<bool> for Check {
    fn from(works: bool) -> Self {
        if works { Self::Works } else { Self::Missing }
    }
}

//! Reads files that an agent could have replaced with something else.

use std::{
    ffi::OsString,
    fs::{File, OpenOptions},
    io::{self, ErrorKind, Read},
    os::{
        fd::OwnedFd,
        unix::{ffi::OsStringExt, fs::OpenOptionsExt},
    },
    path::{Path, PathBuf},
};

use anyhow::{Context, Result};
use hotdesk_files::open_plain;
use rustix::fs::{Mode, OFlags, openat, readlinkat};

use crate::Copies;

/// Without following a link, and without waiting for the other side of a named pipe
pub(crate) const OPEN: OFlags = OFlags::RDONLY
    .union(OFlags::NOFOLLOW)
    .union(OFlags::NONBLOCK)
    .union(OFlags::CLOEXEC);

pub(crate) fn open(path: &Path) -> io::Result<File> {
    OpenOptions::new()
        .read(true)
        .custom_flags(OPEN.bits().cast_signed())
        .open(path)
}

/// What is at a path in the state
pub enum Content {
    Missing,
    File(Vec<u8>),
    Link,
    TooLarge,
}

/// Reads a file, but does not follow a link. An agent could have created it.
pub fn read(path: &Path, limit: u64) -> Result<Content> {
    let file = match open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(Content::Missing),
        Err(_) if path.is_symlink() => return Ok(Content::Link),
        Err(error) => return Err(error).with_context(|| format!("cannot read {}", path.display())),
    };
    let metadata = file.metadata()?;
    if !metadata.is_file() {
        // The agent cannot read it either.
        return Ok(Content::Missing);
    }
    if metadata.len() > limit {
        return Ok(Content::TooLarge);
    }
    let mut content = Vec::new();
    file.take(limit)
        .read_to_end(&mut content)
        .with_context(|| format!("cannot read {}", path.display()))?;
    Ok(Content::File(content))
}

/// Reads a file of the user, or one in the Nix store that a link leads to. Follows no other link, also not on the way.
/// `name` is relative to the folder, which has to be free of links.
pub fn read_plain(folder: &Path, name: &Path, max: u64, copies: &Copies) -> Option<Vec<u8>> {
    let path = folder.join(name);
    let parent = OwnedFd::from(open_plain(path.parent()?).ok()?);
    let entry = path.file_name()?;
    if let Ok(destination) = readlinkat(&parent, entry, Vec::new()) {
        let destination = PathBuf::from(OsString::from_vec(destination.into_bytes()));
        return copies
            .contains(&destination)
            .then(|| copies.read(&destination))?;
    }
    let file = File::from(openat(&parent, entry, OPEN, Mode::empty()).ok()?);
    let metadata = file.metadata().ok()?;
    if !metadata.is_file() || metadata.len() > max {
        return None;
    }
    let mut content = Vec::new();
    file.take(max).read_to_end(&mut content).ok()?;
    Some(content)
}

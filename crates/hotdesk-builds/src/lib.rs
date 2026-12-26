//! Looks after the folder in which VMs keep what Nix has built.
//!
//! It is a binary cache that several VMs write to at the same time. All files are next to each other:
//!
//!   <hash>.narinfo           describes a result. The hash is the one in the name of its store path
//!   <hash>-<other>.nar.zst   its content
//!   .<hash>.<other>          a file that is not complete yet
//!
//! An agent decides what is in there, and can change it at any time. That is why nothing here opens a file, follows a
//! link or relies on what it has seen a moment ago. Everything starts at the folder itself, which no VM can replace.
//! Whatever has another name or is not a file is deleted.

mod remove;

use std::{
    collections::HashMap,
    ffi::{CStr, CString},
    fs::{self, DirBuilder, Permissions},
    io::{self, ErrorKind},
    os::{
        fd::OwnedFd,
        unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt},
    },
    path::{Path, PathBuf},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use anyhow::{Context, Result};
use rustix::{
    fs::{AtFlags, Dir, FileType, statat},
    io::Errno,
};

use crate::remove::{open_folder, remove, set_aside};

/// Nix reads this before everything else, and does not work at all if it makes no sense. It writes a new one if there is
/// none.
const INFO: &CStr = c"nix-cache-info";

/// The part of a store path that Nix finds a result by
const HASH_LENGTH: usize = 32;
const HASH_LETTERS: &[u8] = b"0123456789abcdfghijklmnpqrsvwxyz";

/// Each file counts as at least this much. Otherwise, there could be so many small ones that nobody can look at all of
/// them at the end of a session.
const LEAST_SPACE: u64 = 64 << 10;

/// More files are not looked at in one go. Several times as many as there can be within a reasonable limit.
const MAX_FILES: usize = 400_000;

/// How long looking and deleting may take at the end of a session. A later one that changes something goes on.
const CLEANING: Duration = Duration::from_secs(1);

/// How much of that is for looking. The rest is enough to delete some of what was found.
const LOOKING: Duration = Duration::from_millis(500);

/// The folder of one project
#[derive(Debug, Clone)]
pub struct Builds {
    folder: PathBuf,
}

/// What the folder was like at a certain time
#[derive(Debug, PartialEq, Eq)]
pub struct State {
    /// Nothing if there is something to delete in any case.
    changed: Option<(i64, i64)>,
}

/// The files of one result, or a single one that is not complete
#[derive(Debug, Default)]
struct Entry {
    files: Vec<CString>,
    space: u64,
    /// In seconds
    used: u64,
}

impl Builds {
    /// The folder does not have to exist, but the one around it must be out of the reach of any VM.
    pub fn new(folder: PathBuf) -> Self {
        Self { folder }
    }

    pub fn folder(&self) -> &Path {
        &self.folder
    }

    /// Makes the folder ready for another VM, whatever others have done to it or are doing right now. They cannot make
    /// this take long, but they can make it fail.
    pub fn open(&self) -> Result<State> {
        let prepare = || -> Result<State> {
            DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(&self.folder)?;
            // It can be a folder that a VM fills all the time, so there is no time to delete it.
            let is_left = set_aside(&self.accessible()?, INFO)?;
            Ok(match self.state()? {
                _ if is_left => State { changed: None },
                state => state,
            })
        };
        prepare().with_context(|| format!("cannot use {}", self.folder.display()))
    }

    /// Opens the folder, also if a VM has removed all rights from it.
    fn accessible(&self) -> io::Result<OwnedFd> {
        fs::set_permissions(&self.folder, Permissions::from_mode(0o700))?;
        Ok(open_folder(&self.folder)?)
    }

    /// It differs if a file was added or removed since then. A VM cannot hide that.
    pub fn state(&self) -> Result<State> {
        let metadata = fs::symlink_metadata(&self.folder)?;
        Ok(State {
            changed: Some((metadata.ctime(), metadata.ctime_nsec())),
        })
    }

    /// How much space it takes on the host, or nothing if there are no results.
    pub fn space(&self) -> Result<Option<u64>> {
        let folder = match self.accessible() {
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
            folder => folder.with_context(|| format!("cannot read {}", self.folder.display()))?,
        };
        let mut space = None;
        for entry in Dir::read_from(&folder)?.take(MAX_FILES) {
            let entry = entry?;
            if hash(entry.file_name()).is_some()
                && let Ok(stat) = statat(&folder, entry.file_name(), AtFlags::SYMLINK_NOFOLLOW)
            {
                *space.get_or_insert(0) += u64::try_from(stat.st_blocks).unwrap_or_default() * 512;
            }
        }
        Ok(space)
    }

    /// Deletes everything in the folder. It stays itself, because VMs that still run can go on to use it.
    pub fn clear(&self) -> Result<()> {
        let clear = || -> Result<()> {
            let folder = match self.accessible() {
                Err(error) if error.kind() == ErrorKind::NotFound => return Ok(()),
                folder => folder?,
            };
            remove::empty(&folder, &folder, &|| false)?;
            Ok(())
        };
        clear().with_context(|| format!("cannot delete what is in {}", self.folder.display()))
    }

    /// Deletes what was not used for the longest time until the rest takes at most `limit` bytes, and everything that
    /// does not belong there. Stops soon after `stopped` returns true, or if it takes too long.
    pub fn shrink(&self, limit: u64, stopped: &dyn Fn() -> bool) -> Result<()> {
        let shrink = || -> Result<()> {
            let folder = self.accessible()?;
            let start = Instant::now();
            let is_over = |limit| stopped() || start.elapsed() > limit;
            let Found { entries, foreign } = look(&folder, &|| is_over(LOOKING))?;
            let stopped = || is_over(CLEANING);
            let mut failed = None;
            for name in foreign {
                // One that cannot be deleted must not protect the rest.
                failed = remove(&folder, name, &stopped).err().or(failed);
            }
            let mut space: u64 = entries.iter().map(|entry| entry.space).sum();
            for entry in in_order(entries, limit) {
                if space <= limit || stopped() {
                    break;
                }
                for file in entry.files {
                    failed = remove(&folder, file, &stopped).err().or(failed);
                }
                space -= entry.space;
            }
            failed.map_or(Ok(()), |error| Err(error.into()))
        };
        shrink().with_context(|| format!("cannot delete old files in {}", self.folder.display()))
    }
}

struct Found {
    entries: Vec<Entry>,
    /// What has no place in the folder
    foreign: Vec<CString>,
}

fn look(folder: &OwnedFd, stopped: &dyn Fn() -> bool) -> rustix::io::Result<Found> {
    let now = SystemTime::now().duration_since(UNIX_EPOCH);
    let now = now.unwrap_or_default().as_secs();
    let mut entries = HashMap::<Vec<u8>, Entry>::new();
    let mut foreign = Vec::new();
    let is_special = |name: &CStr| name == c"." || name == c"..";
    let files = Dir::read_from(folder)?.filter(
        |file| !matches!(file, Ok(file) if is_special(file.file_name()) || file.file_name() == INFO),
    );
    for file in files.take(MAX_FILES) {
        if stopped() {
            break;
        }
        let name = file?.file_name().to_owned();
        let stat = match statat(folder, &name, AtFlags::SYMLINK_NOFOLLOW) {
            // Somebody else has deleted it.
            Err(Errno::NOENT) => continue,
            stat => stat?,
        };
        let is_file = FileType::from_raw_mode(stat.st_mode) == FileType::RegularFile;
        let Some(hash) = hash(&name).filter(|_| is_file) else {
            foreign.push(name);
            continue;
        };
        let entry = entries.entry(hash.to_owned()).or_default();
        let space = u64::try_from(stat.st_blocks).unwrap_or_default() * 512;
        entry.space += space.max(LEAST_SPACE);
        // A VM can also set a date in the future.
        let used = u64::try_from(stat.st_mtime).unwrap_or_default().min(now);
        entry.used = entry.used.max(used);
        entry.files.push(name);
    }
    Ok(Found {
        entries: entries.into_values().collect(),
        foreign,
    })
}

/// What should be deleted first comes first. Without the files that are too large for the limit, all others would go for
/// them.
fn in_order(mut entries: Vec<Entry>, limit: u64) -> Vec<Entry> {
    entries.sort_by_key(|entry| (entry.space <= limit, entry.used));
    for entry in &mut entries {
        // Whoever finds the description should also find the content, so it goes first.
        entry
            .files
            .sort_by_key(|name| !name.to_bytes().ends_with(b".narinfo"));
    }
    entries
}

/// The files of a result have this in common. An incomplete one is on its own. Nothing if the name has another form.
fn hash(name: &CStr) -> Option<&[u8]> {
    let name = name.to_bytes();
    let (hash, rest) = name
        .strip_prefix(b".")
        .unwrap_or(name)
        .split_at_checked(HASH_LENGTH)?;
    if !hash.iter().all(|letter| HASH_LETTERS.contains(letter)) {
        return None;
    }
    if name.starts_with(b".") {
        return rest.starts_with(b".").then_some(name);
    }
    (rest == b".narinfo" || rest.starts_with(b"-") && rest.ends_with(b".nar.zst")).then_some(hash)
}

#[cfg(test)]
mod tests;

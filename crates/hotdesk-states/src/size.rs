//! Measures a folder that VMs change at the same time.

use std::{os::fd::OwnedFd, path::Path};

use rustix::{
    fs::{AtFlags, CWD, Dir, FileType, Mode, OFlags, openat, statat},
    io::Result,
};

/// Deeper than any agent stores something. There is an open file for each level.
const MAX_DEPTH: usize = 64;
/// Nobody should have to wait long for the list.
const MAX_ENTRIES: usize = 200_000;

/// The space that something takes on the host
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Size {
    pub bytes: u64,
    /// Otherwise, there is more.
    pub is_complete: bool,
}

/// Follows no link, also if a VM puts one there at this moment.
pub fn of(folder: &Path) -> Size {
    let mut search = Search {
        size: Size {
            bytes: 0,
            is_complete: true,
        },
        entries: 0,
    };
    if openat(CWD, folder, FLAGS, Mode::empty())
        .and_then(|folder| search.add(&folder, 0))
        .is_err()
    {
        search.size.is_complete = false;
    }
    search.size
}

const FLAGS: OFlags = OFlags::RDONLY
    .union(OFlags::DIRECTORY)
    .union(OFlags::NOFOLLOW)
    .union(OFlags::CLOEXEC);

struct Search {
    size: Size,
    entries: usize,
}

impl Search {
    fn add(&mut self, folder: &OwnedFd, depth: usize) -> Result<()> {
        for entry in Dir::read_from(folder)? {
            let entry = entry?;
            let name = entry.file_name();
            if name == c"." || name == c".." {
                continue;
            }
            self.entries += 1;
            if self.entries > MAX_ENTRIES {
                self.size.is_complete = false;
                return Ok(());
            }
            // It can be gone by now.
            let Ok(metadata) = statat(folder, name, AtFlags::SYMLINK_NOFOLLOW) else {
                continue;
            };
            let blocks = u64::try_from(metadata.st_blocks).unwrap_or_default();
            self.size.bytes = self.size.bytes.saturating_add(blocks.saturating_mul(512));
            if FileType::from_raw_mode(metadata.st_mode) != FileType::Directory {
                continue;
            }
            let is_complete = depth < MAX_DEPTH
                && openat(folder, name, FLAGS, Mode::empty())
                    .and_then(|inner| self.add(&inner, depth + 1))
                    .is_ok();
            self.size.is_complete &= is_complete;
        }
        Ok(())
    }
}

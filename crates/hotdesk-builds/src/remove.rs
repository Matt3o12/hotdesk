//! Deletes what a VM has put into a folder, while it can go on to change everything in there.
//!
//! Each step names something directly in a folder that is open, and never follows a link, so it cannot reach anything
//! else. Folders in folders are first moved to the top. This works for any depth, with one open folder at a time.

use std::{
    ffi::{CStr, CString},
    path::Path,
    sync::atomic::{AtomicU64, Ordering},
    time::{SystemTime, UNIX_EPOCH},
};

use rustix::{
    fd::{AsFd, OwnedFd},
    fs::{AtFlags, CWD, Dir, FileType, Mode, OFlags, openat, renameat, statat, unlinkat},
    io::{Errno, Result},
};

/// So many names are read before they are deleted.
const AT_ONCE: usize = 1000;

pub fn open_folder(path: &Path) -> Result<OwnedFd> {
    open(CWD, path)
}

fn open(parent: impl AsFd, path: impl rustix::path::Arg) -> Result<OwnedFd> {
    let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    openat(parent, path, flags, Mode::empty())
}

/// Deletes this from the folder `top`, whatever it is. It can also be missing. If `stopped` returns true, the rest stays
/// there.
pub fn remove(top: &OwnedFd, name: CString, stopped: &dyn Fn() -> bool) -> Result<()> {
    let mut names = vec![name];
    while let Some(name) = names.pop() {
        if stopped() {
            return Ok(());
        }
        if remove_file(top, &name)? {
            continue;
        }
        make_accessible(top, &name)?;
        let folder = open(top, &name)?;
        names.extend(empty(top, &folder, stopped)?);
        if !stopped() {
            match unlinkat(top, &name, AtFlags::REMOVEDIR) {
                Ok(()) | Err(Errno::NOENT) => {}
                Err(error) => return Err(error),
            }
        }
    }
    Ok(())
}

/// Takes this away from its name, whatever it is and without reading it. Returns whether something is left, which has
/// another name then.
pub fn set_aside(folder: &OwnedFd, name: &CStr) -> Result<bool> {
    if remove_file(folder, name)? {
        return Ok(false);
    }
    match make_accessible(folder, name).and_then(|()| renameat(folder, name, folder, new_name())) {
        Ok(()) => Ok(true),
        Err(Errno::NOENT) => Ok(false),
        Err(error) => Err(error),
    }
}

/// Deletes everything in the folder. If it is not `top`, the folders in it are moved there, and their new names are
/// returned.
pub fn empty(top: &OwnedFd, folder: &OwnedFd, stopped: &dyn Fn() -> bool) -> Result<Vec<CString>> {
    let is_top = std::ptr::eq(top, folder);
    let mut moved = Vec::new();
    loop {
        // Changing a folder while reading it can hide some of it.
        let mut names = Vec::new();
        for entry in Dir::read_from(folder)? {
            let name = entry?.file_name().to_owned();
            if name.as_c_str() != c"." && name.as_c_str() != c".." {
                names.push(name);
            }
            if names.len() == AT_ONCE {
                break;
            }
        }
        if names.is_empty() {
            return Ok(moved);
        }
        for name in names {
            if stopped() {
                return Ok(moved);
            }
            if is_top {
                remove(top, name, stopped)?;
            } else if !remove_file(folder, &name)? {
                make_accessible(folder, &name)?;
                let new = new_name();
                match renameat(folder, &name, top, &new) {
                    Ok(()) => moved.push(new),
                    Err(Errno::NOENT) => {}
                    Err(error) => return Err(error),
                }
            }
        }
    }
}

/// Returns false if it is a folder.
fn remove_file(folder: &OwnedFd, name: &CStr) -> Result<bool> {
    match unlinkat(folder, name, AtFlags::empty()) {
        Ok(()) | Err(Errno::NOENT) => Ok(true),
        Err(error) => match statat(folder, name, AtFlags::SYMLINK_NOFOLLOW) {
            Ok(stat) if FileType::from_raw_mode(stat.st_mode) == FileType::Directory => Ok(false),
            Err(Errno::NOENT) => Ok(true),
            _ => Err(error),
        },
    }
}

/// The VM can have removed all rights from a folder. Without them, it can neither be read nor moved.
#[cfg(target_os = "macos")]
fn make_accessible(parent: &OwnedFd, name: &CStr) -> Result<()> {
    rustix::fs::chmodat(parent, name, Mode::RWXU, AtFlags::SYMLINK_NOFOLLOW)
}

/// The same for Linux, where not every version can change the rights of something without following links.
#[cfg(not(target_os = "macos"))]
fn make_accessible(parent: &OwnedFd, name: &CStr) -> Result<()> {
    use std::os::fd::AsRawFd;
    let flags = OFlags::PATH | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    let folder = openat(parent, name, flags, Mode::empty())?;
    rustix::fs::chmod(format!("/proc/self/fd/{}", folder.as_raw_fd()), Mode::RWXU)
}

/// One that nothing in the folder has, unless somebody wants to be in the way.
fn new_name() -> CString {
    static COUNT: AtomicU64 = AtomicU64::new(0);
    let time = SystemTime::now().duration_since(UNIX_EPOCH);
    let time = time.unwrap_or_default().as_nanos();
    let count = COUNT.fetch_add(1, Ordering::Relaxed);
    let name = format!("deleted-{}-{time}-{count}", std::process::id());
    CString::new(name).unwrap_or_default()
}

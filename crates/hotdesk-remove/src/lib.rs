//! Deletes what a VM has put into a folder, while it can go on to change everything in there.
//!
//! Each step names something directly in a folder that is open, and never follows a link, so it cannot reach anything
//! else. Folders in folders are first moved to the top. This works for any depth, with one open folder at a time, and a VM
//! cannot prevent it by taking away rights. The usual function needs an open file for each level, and fails there.
//!
//! Several can delete the same at once. What is already gone is never an error.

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

const FOLDER: OFlags = OFlags::RDONLY
    .union(OFlags::DIRECTORY)
    .union(OFlags::NOFOLLOW)
    .union(OFlags::CLOEXEC);

/// Deletes a folder with everything in it. No VM may write to the folder any more, because it is only gone once it is empty.
pub fn tree(path: &Path) -> Result<()> {
    if let Some(folder) = if_there(open_accessible(path))? {
        empty(&folder, &|| false)?;
        if_there(unlinkat(CWD, path, AtFlags::REMOVEDIR))?;
    }
    Ok(())
}

/// Opens a folder after giving its owner all rights, because a VM can have removed them. No VM may be able to replace the
/// folder itself.
pub fn open_accessible(path: &Path) -> Result<OwnedFd> {
    open_in(CWD, path)
}

/// The same for something in a folder, which a VM may replace at any time. Without all rights, it can neither be read nor
/// moved.
#[cfg(target_os = "macos")]
fn open_in(parent: impl AsFd, path: impl rustix::path::Arg + Copy) -> Result<OwnedFd> {
    rustix::fs::chmodat(&parent, path, Mode::RWXU, AtFlags::SYMLINK_NOFOLLOW)?;
    openat(parent, path, FOLDER, Mode::empty())
}

/// The same for Linux, where not every version can change the rights of something without following links.
#[cfg(not(target_os = "macos"))]
fn open_in(parent: impl AsFd, path: impl rustix::path::Arg) -> Result<OwnedFd> {
    use std::os::fd::AsRawFd;
    let folder = openat(parent, path, FOLDER | OFlags::PATH, Mode::empty())?;
    rustix::fs::chmod(format!("/proc/self/fd/{}", folder.as_raw_fd()), Mode::RWXU).map_err(
        |error| match error {
            // The folder is there, so /proc is missing. Nobody may take this for a folder that is gone.
            Errno::NOENT => Errno::NOTSUP,
            error => error,
        },
    )?;
    openat(folder, c".", FOLDER, Mode::empty())
}

/// Deletes everything in the folder, but not the folder itself. If `stopped` returns true, the rest stays there.
pub fn empty(folder: &OwnedFd, stopped: &dyn Fn() -> bool) -> Result<()> {
    loop {
        let names = some_names(folder)?;
        if names.is_empty() {
            return Ok(());
        }
        for name in names {
            if stopped() {
                return Ok(());
            }
            remove(folder, name, stopped)?;
        }
    }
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
        let Some(folder) = if_there(open_in(top, name.as_c_str()))? else {
            continue;
        };
        names.extend(move_up(top, &folder, stopped)?);
        if !stopped() {
            if_there(unlinkat(top, &name, AtFlags::REMOVEDIR))?;
        }
    }
    Ok(())
}

/// Takes this away from its name, whatever it is and without reading it. Returns whether something is left, which has
/// another name then.
pub fn set_aside(folder: &OwnedFd, name: &CStr) -> Result<bool> {
    Ok(!remove_file(folder, name)? && rename(folder, name, folder)?.is_some())
}

/// Deletes all files in the folder, and moves the folders in it to `top`. Returns their new names.
fn move_up(top: &OwnedFd, folder: &OwnedFd, stopped: &dyn Fn() -> bool) -> Result<Vec<CString>> {
    let mut moved = Vec::new();
    loop {
        let names = some_names(folder)?;
        if names.is_empty() {
            return Ok(moved);
        }
        for name in names {
            if stopped() {
                return Ok(moved);
            }
            if !remove_file(folder, &name)? {
                moved.extend(rename(folder, &name, top)?);
            }
        }
    }
}

/// Moves a folder to another one, and returns its new name. Nothing if it is gone.
fn rename(from: &OwnedFd, name: &CStr, to: &OwnedFd) -> Result<Option<CString>> {
    let new = new_name();
    // Opening it gives it the rights that moving it needs.
    let renamed = open_in(from, name).and_then(|_| renameat(from, name, to, new.as_c_str()));
    Ok(if_there(renamed)?.map(|()| new))
}

/// The first names in a folder, because changing it while reading it can hide some. Only empty if the folder is.
fn some_names(folder: &OwnedFd) -> Result<Vec<CString>> {
    let mut names = Vec::new();
    // It can be opened, but not read, if somebody else has deleted it.
    let Some(entries) = if_there(Dir::read_from(folder))? else {
        return Ok(names);
    };
    for entry in entries {
        let name = entry?.file_name().to_owned();
        if name.as_c_str() != c"." && name.as_c_str() != c".." {
            names.push(name);
        }
        if names.len() == AT_ONCE {
            break;
        }
    }
    Ok(names)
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

/// One that nothing in the folder has, unless somebody wants to be in the way.
fn new_name() -> CString {
    static COUNT: AtomicU64 = AtomicU64::new(0);
    let time = SystemTime::now().duration_since(UNIX_EPOCH);
    let time = time.unwrap_or_default().as_nanos();
    let count = COUNT.fetch_add(1, Ordering::Relaxed);
    let name = format!("deleted-{}-{time}-{count}", std::process::id());
    CString::new(name).unwrap_or_default()
}

fn if_there<T>(result: Result<T>) -> Result<Option<T>> {
    match result {
        Err(Errno::NOENT) => Ok(None),
        result => result.map(Some),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        fs::{self, Permissions},
        os::unix::fs::{PermissionsExt, symlink},
        thread,
    };

    fn set_mode(path: &Path, mode: u32) {
        fs::set_permissions(path, Permissions::from_mode(mode)).unwrap();
    }

    #[test]
    fn a_vm_cannot_prevent_the_deletion() {
        let root = tempfile::tempdir().unwrap();
        let tree_folder = root.path().join("tree");
        fs::create_dir(&tree_folder).unwrap();
        let mut folder = open_accessible(&tree_folder).unwrap();
        let name = "x".repeat(200);
        // Longer than any path can be, and more folders than can be open at once
        for _ in 0..600 {
            rustix::fs::mkdirat(&folder, &name, Mode::RWXU).unwrap();
            folder = open_in(&folder, name.as_str()).unwrap();
        }
        fs::create_dir_all(tree_folder.join("closed/inner/more")).unwrap();
        fs::write(tree_folder.join("closed/inner/file"), "").unwrap();
        for closed in ["closed/inner/more", "closed/inner", "closed", ""] {
            set_mode(&tree_folder.join(closed), 0o0);
        }
        tree(&tree_folder).unwrap();
        tree(&tree_folder).unwrap();
        assert_eq!(fs::read_dir(root.path()).unwrap().count(), 0);
    }

    #[test]
    fn links_are_never_followed() {
        let root = tempfile::tempdir().unwrap();
        let (outside, inside) = (root.path().join("outside"), root.path().join("inside"));
        fs::create_dir_all(inside.join("folder")).unwrap();
        fs::create_dir(&outside).unwrap();
        fs::write(outside.join("file"), "mine").unwrap();
        set_mode(&outside, 0o500);
        for link in ["link", "folder/link"] {
            symlink(&outside, inside.join(link)).unwrap();
            assert!(open_accessible(&inside.join(link)).is_err());
        }
        tree(&inside).unwrap();
        assert!(!inside.exists());
        assert_eq!(fs::read(outside.join("file")).unwrap(), b"mine");
        let mode = outside.metadata().unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o500);
    }

    #[test]
    fn several_can_delete_the_same() {
        let root = tempfile::tempdir().unwrap();
        for round in 0..20 {
            let folder = root.path().join(round.to_string());
            for number in 0..30 {
                let inner = folder.join(format!("{number}/a/b"));
                fs::create_dir_all(&inner).unwrap();
                fs::write(inner.join("file"), "").unwrap();
            }
            thread::scope(|scope| {
                for _ in 0..2 {
                    scope.spawn(|| tree(&folder).unwrap());
                }
            });
            assert!(!folder.exists());
        }
    }

    #[test]
    fn whatever_has_a_name_can_be_set_aside() {
        let root = tempfile::tempdir().unwrap();
        let folder = open_accessible(root.path()).unwrap();
        assert!(!set_aside(&folder, c"name").unwrap());
        fs::write(root.path().join("name"), "").unwrap();
        assert!(!set_aside(&folder, c"name").unwrap());
        fs::create_dir_all(root.path().join("name/inner")).unwrap();
        assert!(set_aside(&folder, c"name").unwrap());
        assert!(!root.path().join("name").exists());
        assert_eq!(fs::read_dir(root.path()).unwrap().count(), 1);
    }
}

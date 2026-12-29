//! Deletes a folder that a VM has filled as it wanted.

use std::{
    collections::hash_map::RandomState,
    fs,
    hash::BuildHasher,
    io::{ErrorKind, Result},
    path::Path,
};

use rustix::fs::Mode;

/// Follows no link. No VM may write to the folder any more.
///
/// The usual function needs an open file for each level, so a VM could prevent it with many folders in each other, or
/// with one that nobody may read. This one moves them up, so no path gets long.
pub fn tree(root: &Path) -> Result<()> {
    match fs::symlink_metadata(root) {
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(()),
        metadata => metadata?,
    };
    if_there(open_up(root))?;
    // No VM could know this name.
    let name = format!("{:x}-", RandomState::new().hash_one(root));
    let mut count = 0u64;
    loop {
        let mut is_empty = true;
        for entry in if_there(fs::read_dir(root))?.into_iter().flatten() {
            is_empty = false;
            let entry = entry?;
            let path = entry.path();
            if !entry.file_type()?.is_dir() {
                if_there(fs::remove_file(path))?;
                continue;
            }
            if_there(open_up(&path))?;
            for inner in if_there(fs::read_dir(&path))?.into_iter().flatten() {
                let inner = inner?;
                if inner.file_type()?.is_dir() {
                    if_there(open_up(&inner.path()))?;
                    if_there(fs::rename(
                        inner.path(),
                        root.join(format!("{name}{count}")),
                    ))?;
                    count += 1;
                } else {
                    if_there(fs::remove_file(inner.path()))?;
                }
            }
            if_there(fs::remove_dir(path))?;
        }
        if is_empty {
            break;
        }
    }
    if_there(fs::remove_dir(root)).map(drop)
}

/// A VM can take away the right to look into a folder. Follows no link at this place.
#[cfg(target_os = "macos")]
fn open_up(folder: &Path) -> Result<()> {
    use rustix::fs::{AtFlags, CWD, chmodat};
    Ok(chmodat(CWD, folder, Mode::RWXU, AtFlags::SYMLINK_NOFOLLOW)?)
}

/// The same for Linux, where not every version can change the rights of something without following links.
#[cfg(not(target_os = "macos"))]
fn open_up(folder: &Path) -> Result<()> {
    use rustix::fs::{OFlags, chmod, open};
    use std::os::fd::AsRawFd;
    let flags = OFlags::PATH | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    let folder = open(folder, flags, Mode::empty())?;
    Ok(chmod(
        format!("/proc/self/fd/{}", folder.as_raw_fd()),
        Mode::RWXU,
    )?)
}

/// Somebody else can delete the same at the same time.
fn if_there<T>(result: Result<T>) -> Result<Option<T>> {
    match result {
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
        result => result.map(Some),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::{PermissionsExt, symlink};

    #[test]
    fn rights_are_never_changed_through_a_link() {
        let folder = tempfile::tempdir().unwrap();
        let (outside, link) = (folder.path().join("outside"), folder.path().join("link"));
        fs::create_dir(&outside).unwrap();
        fs::set_permissions(&outside, fs::Permissions::from_mode(0o500)).unwrap();
        symlink(&outside, &link).unwrap();
        let mode = || outside.metadata().unwrap().permissions().mode() & 0o777;
        // Whether this is an error depends on the system.
        let _ = open_up(&link);
        assert_eq!(mode(), 0o500);
        fs::set_permissions(&outside, fs::Permissions::from_mode(0o0)).unwrap();
        open_up(&outside).unwrap();
        assert_eq!(mode(), 0o700);
    }
}

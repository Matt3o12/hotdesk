//! Names a folder for the framework so that nobody can replace it.
//!
//! The framework resolves a path again, some time after hotdesk has decided that the folder may be shared.
//! Until then, a VM that is already running could replace a folder in its project with a link to
//! somewhere else. macOS also offers every file under the numbers of its volume and itself, and
//! these only ever refer to the folder that was opened here.

use std::{
    ffi::OsStr,
    fs,
    os::{
        fd::OwnedFd,
        unix::{ffi::OsStrExt, fs::MetadataExt},
    },
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, ensure};
use rustix::fs::{Mode, OFlags, fstat, getpath, open as open_file};

/// The path that the framework should use. It is valid as long as the folder stays open: after that, a
/// new folder could get the same number.
pub fn open(folder: &Path) -> Result<(PathBuf, OwnedFd)> {
    let name = folder.display();
    let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW_ANY | OFlags::CLOEXEC;
    let file = open_file(folder, flags, Mode::empty()).with_context(|| {
        format!("cannot open {name}. If it was just removed or replaced, please try again")
    })?;
    let real = getpath(&file)?;
    ensure!(
        OsStr::from_bytes(real.as_bytes()) == folder.as_os_str(),
        "{name} is not the real path of this folder"
    );

    let stat = fstat(&file)?;
    let path = format!("/.vol/{}/{}", stat.st_dev, stat.st_ino);
    let found = fs::metadata(&path).is_ok_and(|found| found.ino() == stat.st_ino && found.is_dir());
    ensure!(
        found,
        "{name} cannot be shared with a VM, because its volume does not support this. Folders on \
         APFS volumes work"
    );
    Ok((path.into(), file))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, os::unix::fs::symlink};

    #[test]
    fn a_replaced_folder_is_noticed() {
        let root = tempfile::tempdir().unwrap();
        let root = fs::canonicalize(root.path()).unwrap();
        let folder = root.join("a, b/c");
        fs::create_dir_all(&folder).unwrap();
        fs::write(folder.join("file"), "right").unwrap();
        let (path, _open) = open(&folder).unwrap();

        // The other folder has the same content, and is reached through a parent that is a link.
        fs::create_dir_all(root.join("other/c")).unwrap();
        fs::rename(root.join("a, b"), root.join("moved")).unwrap();
        symlink(root.join("other"), root.join("a, b")).unwrap();
        assert!(open(&folder).is_err());
        let content = fs::read(path.join("file")).unwrap();
        assert_eq!(content, b"right");
    }

    #[test]
    fn other_ways_to_the_same_folder_are_refused() {
        let root = tempfile::tempdir().unwrap();
        let root = fs::canonicalize(root.path()).unwrap();
        let hidden = Path::new("/.nofollow").join(root.strip_prefix("/").unwrap());
        assert!(open(&root).is_ok());
        assert!(open(&hidden).is_err());
    }
}

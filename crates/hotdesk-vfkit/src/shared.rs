//! Names a folder for vfkit so that nobody can replace it.
//!
//! vfkit resolves a path again, some time after hotdesk has decided that the folder may be shared.
//! Until then, a VM that is already running could replace a folder in its project with a link to
//! somewhere else. macOS also offers every file under the numbers of its volume and itself, and
//! these only ever refer to the folder that was opened here.

use std::{os::fd::OwnedFd, path::Path};

use anyhow::Result;

/// The path that vfkit should use. It is valid as long as the folder stays open: after that, a
/// new folder could get the same number.
#[cfg(target_os = "macos")]
pub fn open(folder: &Path) -> Result<(String, OwnedFd)> {
    use std::{ffi::OsStr, fs, os::unix::ffi::OsStrExt, os::unix::fs::MetadataExt};

    use anyhow::{Context, ensure};
    use rustix::fs::{Mode, OFlags, fstat, getpath, open};

    let name = folder.display();
    let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW_ANY | OFlags::CLOEXEC;
    let file = open(folder, flags, Mode::empty())
        .with_context(|| format!("cannot open {name}, or it was replaced"))?;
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
    Ok((path, file))
}

#[cfg(not(target_os = "macos"))]
pub fn open(_: &Path) -> Result<(String, OwnedFd)> {
    anyhow::bail!("vfkit only shares folders on macOS")
}

#[cfg(all(test, target_os = "macos"))]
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
        assert!(!path.contains(','));

        // The other folder has the same content, and is reached through a parent that is a link.
        fs::create_dir_all(root.join("other/c")).unwrap();
        fs::rename(root.join("a, b"), root.join("moved")).unwrap();
        symlink(root.join("other"), root.join("a, b")).unwrap();
        assert!(open(&folder).is_err());
        let content = fs::read(Path::new(&path).join("file")).unwrap();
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

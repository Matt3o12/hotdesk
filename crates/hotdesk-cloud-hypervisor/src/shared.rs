//! Opens a folder so that nobody can replace it.
//!
//! virtiofsd starts some time after hotdesk has decided that a folder may be shared. Until then, a VM that is
//! already running could replace a folder in its project with a link to somewhere else. virtiofsd therefore gets
//! the folder that was opened here, and not its path.

use std::{
    fs,
    os::fd::{AsRawFd, OwnedFd},
    path::Path,
};

use anyhow::{Context, Result, ensure};
use rustix::fs::{CWD, Mode, OFlags, ResolveFlags, openat2};

pub fn open(folder: &Path) -> Result<OwnedFd> {
    let name = folder.display();
    let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC;
    let file = openat2(CWD, folder, flags, Mode::empty(), ResolveFlags::NO_SYMLINKS).with_context(
        || format!("cannot open {name}. If it was just removed or replaced, please try again"),
    )?;
    let real = fs::read_link(format!("/proc/self/fd/{}", file.as_raw_fd()))?;
    ensure!(real == folder, "{name} is not the real path of this folder");
    Ok(file)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    #[test]
    fn a_replaced_folder_is_noticed() {
        let root = tempfile::tempdir().unwrap();
        let root = fs::canonicalize(root.path()).unwrap();
        let folder = root.join("a/c");
        fs::create_dir_all(&folder).unwrap();
        fs::write(folder.join("file"), "right").unwrap();
        let file = open(&folder).unwrap();

        // The other folder has the same content, and is reached through a parent that is a link.
        fs::create_dir_all(root.join("other/c")).unwrap();
        fs::rename(root.join("a"), root.join("moved")).unwrap();
        symlink(root.join("other"), root.join("a")).unwrap();
        assert!(open(&folder).is_err());
        assert!(open(&root.join("moved/../moved")).is_err());
        let path = format!("/proc/{}/fd/{}/.", std::process::id(), file.as_raw_fd());
        let content = fs::read(Path::new(&path).join("file")).unwrap();
        assert_eq!(content, b"right");
    }
}

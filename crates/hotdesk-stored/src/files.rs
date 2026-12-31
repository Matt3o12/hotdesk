//! Files and folders that only the user can read or change.

use std::{
    fs::{self, DirBuilder, DirEntry, File},
    io::{ErrorKind, Read, Write},
    os::unix::fs::{DirBuilderExt, OpenOptionsExt},
    path::Path,
    process,
    sync::atomic::{AtomicU64, Ordering},
};

use anyhow::{Context, Result, ensure};
use rustix::fs::OFlags;

/// With those around it that are missing. Nothing happens if it exists.
pub fn create_folder(folder: &Path) -> Result<()> {
    DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(folder)
        .with_context(|| format!("cannot create {}", folder.display()))
}

/// Everything in a folder, in no order. Nothing if the folder is missing.
pub fn entries(folder: &Path) -> Result<Vec<DirEntry>> {
    let entries = match fs::read_dir(folder) {
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
        entries => entries.and_then(Iterator::collect),
    };
    entries.with_context(|| format!("cannot read {}", folder.display()))
}

/// Replaces a file in one step, so that nobody ever finds a part of it, also after a power failure. Until then, there is a
/// file next to it whose name starts with a dot.
pub fn write(file: &Path, content: &[u8]) -> Result<()> {
    static NUMBER: AtomicU64 = AtomicU64::new(0);
    let folder = file.parent().context("this is no file")?;
    let number = NUMBER.fetch_add(1, Ordering::Relaxed);
    let new = folder.join(format!(".new-{}-{number}", process::id()));
    let write = || {
        // Left behind by an earlier process with the same number
        match fs::remove_file(&new) {
            Err(error) if error.kind() != ErrorKind::NotFound => return Err(error),
            _ => {}
        }
        let mut options = File::options();
        let mut opened = options
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&new)?;
        opened.write_all(content)?;
        opened.sync_all()?;
        fs::rename(&new, file)?;
        File::open(folder)?.sync_all()
    };
    write()
        .inspect_err(|_| {
            let _ = fs::remove_file(&new);
        })
        .with_context(|| format!("cannot write to {}", folder.display()))
}

/// Deletes a file. Nothing happens if there is none.
pub fn remove_file(file: &Path) -> Result<()> {
    match fs::remove_file(file) {
        Err(error) if error.kind() != ErrorKind::NotFound => {
            Err(error).with_context(|| format!("cannot delete {}", file.display()))
        }
        _ => Ok(()),
    }
}

/// The content of a file, or nothing if there is none. Fails for everything that [`write`] does not create, such as a link,
/// and for more than `max` bytes.
pub fn read(file: &Path, max: u64) -> Result<Option<Vec<u8>>> {
    // Without waiting, in case it is something like a pipe
    let flags = OFlags::NOFOLLOW | OFlags::NONBLOCK;
    let flags = i32::try_from(flags.bits())?;
    let opened = match File::options().read(true).custom_flags(flags).open(file) {
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
        opened => opened?,
    };
    ensure!(opened.metadata()?.is_file(), "it is not a file");
    let mut content = Vec::new();
    opened.take(max + 1).read_to_end(&mut content)?;
    ensure!(content.len() as u64 <= max, "it is too large");
    Ok(Some(content))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::{PermissionsExt, symlink};

    #[test]
    fn a_file_is_replaced_and_private() {
        let root = tempfile::tempdir().unwrap();
        let folder = root.path().join("a/b");
        create_folder(&folder).unwrap();
        create_folder(&folder).unwrap();
        let file = folder.join("file");
        assert_eq!(read(&file, 9).unwrap(), None);
        assert_eq!(entries(&file).unwrap().len(), 0);
        for content in ["first", "2"] {
            write(&file, content.as_bytes()).unwrap();
            assert_eq!(read(&file, 5).unwrap().unwrap(), content.as_bytes());
        }
        let mode = |path: &Path| path.metadata().unwrap().permissions().mode() & 0o777;
        assert_eq!((mode(&folder), mode(&file)), (0o700, 0o600));
        let [entry] = &entries(&folder).unwrap()[..] else {
            panic!("there is more than the file");
        };
        assert_eq!(entry.path(), file);
        assert!(entries(&file).is_err());

        remove_file(&file).unwrap();
        remove_file(&file).unwrap();
        assert_eq!(read(&file, 9).unwrap(), None);
        assert!(remove_file(&folder).is_err());
    }

    #[test]
    fn only_files_are_read() {
        let root = tempfile::tempdir().unwrap();
        let path = |name| root.path().join(name);
        fs::write(path("file"), "123").unwrap();
        symlink(path("file"), path("link")).unwrap();
        symlink(path("missing"), path("nowhere")).unwrap();
        for name in ["link", "nowhere", "."] {
            assert!(read(&path(name), 9).is_err(), "{name}");
        }
        assert!(read(&path("file"), 2).is_err());
        assert!(read(&path("file"), 3).is_ok());
    }

    #[test]
    fn nothing_is_left_after_a_failure() {
        let root = tempfile::tempdir().unwrap();
        fs::create_dir_all(root.path().join("file/inner")).unwrap();
        assert!(write(&root.path().join("file"), b"a").is_err());
        assert_eq!(fs::read_dir(root.path()).unwrap().count(), 1);
    }
}

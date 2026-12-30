//! Says that something stored is in use, also to other processes, and when that was the last time.

use std::{
    fs::{File, TryLockError},
    path::Path,
    time::SystemTime,
};

use anyhow::{Context, Result};

/// As long as this exists, [`is_used`] is true for the file. It ends with the process at the latest.
#[derive(Debug)]
pub struct InUse(#[expect(dead_code, reason = "the lock ends with it")] File);

impl InUse {
    /// The file has to exist. Its time is that of the last use from now on. Several can use it at once.
    pub fn begin(file: &Path) -> Result<Self> {
        let begin = || {
            let file = File::open(file)?;
            // Whoever asks holds a lock only for a moment.
            file.lock_shared()?;
            file.set_modified(SystemTime::now())?;
            Ok::<_, std::io::Error>(file)
        };
        let file = begin().with_context(|| format!("cannot use {}", file.display()))?;
        Ok(Self(file))
    }
}

/// Whether somebody uses it right now. A file that is missing or cannot be read is not in use.
pub fn is_used(file: &Path) -> bool {
    File::open(file).is_ok_and(|file| matches!(file.try_lock(), Err(TryLockError::WouldBlock)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn others_know_what_is_in_use() {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("file");
        assert!(InUse::begin(&file).is_err());
        assert!(!is_used(&file));
        let created = File::create(&file).unwrap();
        let day = Duration::from_hours(24);
        created.set_modified(SystemTime::now() - day).unwrap();
        assert!(!is_used(&file));

        let one = InUse::begin(&file).unwrap();
        let two = InUse::begin(&file).unwrap();
        let used = file.metadata().unwrap().modified().unwrap();
        assert!(used.elapsed().unwrap() < day);
        drop(one);
        assert!(is_used(&file));
        drop(two);
        assert!(!is_used(&file));
    }
}

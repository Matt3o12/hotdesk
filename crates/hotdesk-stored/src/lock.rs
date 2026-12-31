//! Locks between several hotdesks. They end with the file, so also with the process.

use std::{
    fs::{File, TryLockError},
    os::unix::fs::OpenOptionsExt,
    path::Path,
    thread::sleep,
    time::{Duration, Instant},
};

use anyhow::{Context, Result, ensure};

/// The file for a lock, which is created if it is missing. Nobody holds the lock because of this.
pub fn open_lock(file: &Path) -> Result<File> {
    let mut options = File::options();
    options.write(true).create(true).truncate(false).mode(0o600);
    options
        .open(file)
        .with_context(|| format!("cannot open {}", file.display()))
}

/// Asks for a lock without waiting, as [`File::try_lock`] does.
type Attempt = fn(&File) -> Result<(), TryLockError>;

/// The lock, unless somebody else holds it. It ends with the result.
pub fn try_lock(file: &Path) -> Result<Option<File>> {
    attempt(file, File::try_lock)
}

fn attempt(file: &Path, attempt: Attempt) -> Result<Option<File>> {
    let lock = open_lock(file)?;
    match attempt(&lock) {
        Ok(()) => Ok(Some(lock)),
        Err(TryLockError::WouldBlock) => Ok(None),
        Err(TryLockError::Error(error)) => {
            Err(error).with_context(|| format!("cannot lock {}", file.display()))
        }
    }
}

/// For a lock that nobody holds for long. Fails if somebody else does for longer than `timeout`.
pub fn lock(file: &Path, timeout: Duration) -> Result<File> {
    let start = Instant::now();
    loop {
        if let Some(lock) = try_lock(file)? {
            return Ok(lock);
        }
        ensure!(
            start.elapsed() < timeout,
            "another hotdesk does not release {}",
            file.display()
        );
        sleep(Duration::from_millis(5));
    }
}

/// For a lock that somebody can hold for minutes. `how` is [`File::try_lock`], or [`File::try_lock_shared`] if several may
/// hold it together. Calls `waiting` once if it takes longer than `noticeable`, and gives up soon after `stopped` returns
/// true.
pub fn wait_for_lock(
    file: &Path,
    how: Attempt,
    noticeable: Duration,
    waiting: &dyn Fn(),
    stopped: &dyn Fn() -> bool,
) -> Result<File> {
    let start = Instant::now();
    let mut is_mentioned = false;
    loop {
        if let Some(lock) = attempt(file, how)? {
            return Ok(lock);
        }
        ensure!(!stopped(), "interrupted");
        if !is_mentioned && start.elapsed() > noticeable {
            is_mentioned = true;
            waiting();
        }
        sleep(Duration::from_millis(20));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    #[test]
    fn only_one_holds_a_lock() {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("lock");
        let first = lock(&file, Duration::ZERO).unwrap();
        let error = lock(&file, Duration::from_millis(20)).unwrap_err();
        assert!(error.to_string().contains("does not release"), "{error}");
        assert!(try_lock(&file).unwrap().is_none());
        drop(first);
        lock(&file, Duration::ZERO).unwrap();
        assert!(try_lock(&file).unwrap().is_some());
    }

    #[test]
    fn whoever_waits_hears_of_it_once_and_can_stop() {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("lock");
        let wait = |how, waiting: &dyn Fn(), stopped: &dyn Fn() -> bool| {
            wait_for_lock(&file, how, Duration::ZERO, waiting, stopped)
        };
        let shared = wait(File::try_lock_shared, &|| {}, &|| false).unwrap();
        // Others can share it, but nobody gets it alone.
        wait(File::try_lock_shared, &|| {}, &|| false).unwrap();
        let (mentioned, asked) = (Cell::new(0), Cell::new(0));
        let error = wait(
            File::try_lock,
            &|| mentioned.set(mentioned.get() + 1),
            &|| {
                asked.set(asked.get() + 1);
                asked.get() > 3
            },
        );
        assert_eq!(error.unwrap_err().to_string(), "interrupted");
        assert_eq!(mentioned.get(), 1);
        drop(shared);
        wait(File::try_lock, &|| panic!("nobody has it"), &|| false).unwrap();
    }
}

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

/// Holds the lock as long as the result exists. Fails if somebody else holds it for longer than `timeout`.
pub fn lock(file: &Path, timeout: Duration) -> Result<File> {
    let lock = open_lock(file)?;
    let start = Instant::now();
    loop {
        match lock.try_lock() {
            Ok(()) => return Ok(lock),
            Err(TryLockError::WouldBlock) => {}
            Err(TryLockError::Error(error)) => {
                return Err(error).with_context(|| format!("cannot lock {}", file.display()));
            }
        }
        ensure!(
            start.elapsed() < timeout,
            "another hotdesk does not release {}",
            file.display()
        );
        sleep(Duration::from_millis(5));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_one_holds_a_lock() {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("lock");
        let first = lock(&file, Duration::ZERO).unwrap();
        let error = lock(&file, Duration::from_millis(20)).unwrap_err();
        assert!(error.to_string().contains("does not release"), "{error}");
        drop(first);
        lock(&file, Duration::ZERO).unwrap();
    }
}

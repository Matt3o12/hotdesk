//! Ends this process together with hotdesk, however hotdesk ends.

use std::{
    fs::File,
    io::ErrorKind,
    path::Path,
    process::abort,
    thread::{Builder, sleep},
    time::Duration,
};

use anyhow::{Context, Result, ensure};
use rustix::process::{Signal, getpid, kill_process};

/// `lock` is a file that hotdesk has locked as long as it lives. Fails if it is already gone.
pub fn end_with(lock: &Path) -> Result<()> {
    let file = File::open(lock).with_context(|| format!("cannot open {}", lock.display()))?;
    ensure!(
        is_held(&file)?,
        "the hotdesk that has started this VM has ended"
    );
    Builder::new().name("owner".into()).spawn(move || {
        wait(&file);
        // The VM ends with this process. Nothing else has to be done, and nothing may delay it.
        if kill_process(getpid(), Signal::KILL).is_ok() {
            // It can take a moment to arrive. If the process aborted in the meantime, macOS would report a crash.
            sleep(Duration::from_secs(1));
        }
        abort();
    })?;
    Ok(())
}

fn is_held(file: &File) -> Result<bool> {
    match file.try_lock_shared() {
        Ok(()) => Ok(false),
        Err(std::fs::TryLockError::WouldBlock) => Ok(true),
        Err(std::fs::TryLockError::Error(error)) => Err(error.into()),
    }
}

/// Returns once the lock is free, which happens at the moment in which its owner ends. Also if that cannot be found out.
fn wait(file: &File) {
    while let Err(error) = file.lock_shared() {
        if error.kind() != ErrorKind::Interrupted {
            eprintln!("cannot watch hotdesk: {error}");
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{sync::mpsc::channel, thread::spawn};

    #[test]
    fn waits_for_the_end_of_the_owner() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("lock");
        let owner = File::create(&path).unwrap();
        // Nobody holds it.
        assert!(end_with(&path).is_err());
        assert!(end_with(&folder.path().join("missing")).is_err());

        owner.lock().unwrap();
        let file = File::open(&path).unwrap();
        assert!(is_held(&file).unwrap());
        let (sender, ended) = channel();
        spawn(move || {
            wait(&file);
            sender.send(()).unwrap();
        });
        assert!(ended.recv_timeout(Duration::from_millis(200)).is_err());
        owner.unlock().unwrap();
        ended.recv_timeout(Duration::from_secs(20)).unwrap();
    }
}

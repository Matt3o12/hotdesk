//! Keeps the caches of projects between sessions.
//!
//! All caches of a project are on one disk. A session gets a clone of it, which replaces the saved one at the
//! end. The host never looks at what is on it, because an agent decides about that.
//!
//!   lock                       held for a moment by whoever uses the rest
//!   <project>/project          the project's path, to tell the user
//!   <project>/generation       changes when the caches are deleted
//!   <project>/copy.img         the disk, missing until a session has saved one

mod place;

use std::{
    fs::{self, DirBuilder, File, TryLockError},
    io::{ErrorKind, Read},
    os::unix::{
        ffi::{OsStrExt, OsStringExt},
        fs::{DirBuilderExt, MetadataExt},
    },
    path::{Path, PathBuf},
    thread::sleep,
    time::{Duration, Instant},
};

use anyhow::{Context, Result, ensure};
use sha2::{Digest, Sha256};

pub use crate::place::{Places, rule, rule_anywhere};

/// It cannot grow later. This only limits what a project can have at once, because space is only used for
/// what is written.
const SIZE: u64 = 256 << 30;

/// Nobody holds the lock for long.
const LOCK_TIMEOUT: Duration = Duration::from_secs(5);

const LOCK: &str = "lock";
const PROJECT: &str = "project";
const GENERATION: &str = "generation";
const DISK: &str = "copy.img";

/// The caches of all projects, in one folder.
#[derive(Debug, Clone)]
pub struct Caches {
    folder: PathBuf,
}

/// The right to replace the caches of a project. It ends when they are deleted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ticket {
    folder: PathBuf,
    generation: String,
}

/// The caches of one project.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Saved {
    pub project: PathBuf,
    /// The space that they use on the host, in bytes.
    pub space: u64,
}

impl Caches {
    /// The folder does not have to exist.
    pub fn new(folder: PathBuf) -> Self {
        Self { folder }
    }

    /// Creates a disk for a session: a copy of what was saved last, or an empty one. The target has to be on
    /// the same volume.
    pub fn open(&self, project: &Path, target: &Path, mke2fs: &Path) -> Result<Ticket> {
        self.create()?;
        let lock = self.lock()?;
        let folder = self.of(project);
        create_folder(&folder)?;
        let generation = if let Some(generation) = read_generation(&folder) {
            generation
        } else {
            // Left behind if deleting was interrupted
            remove(&folder.join(DISK))?;
            fs::write(folder.join(PROJECT), project.as_os_str().as_bytes())?;
            let generation = random()?;
            fs::write(folder.join(GENERATION), &generation)?;
            generation
        };
        let disk = folder.join(DISK);
        if disk.exists() {
            // Nobody can delete or replace it until this is done.
            hotdesk_disk::clone(&disk, target)?;
        } else {
            drop(lock);
            hotdesk_disk::create(target, SIZE, mke2fs)?;
        }
        Ok(Ticket { folder, generation })
    }

    /// Replaces what was saved with this disk, and moves it for that. It has to be a plain image, and complete,
    /// also after a power failure. Returns false if the caches were deleted since the ticket was given out.
    pub fn save(&self, ticket: &Ticket, disk: &Path) -> Result<bool> {
        let _lock = self.lock()?;
        if read_generation(&ticket.folder).as_ref() != Some(&ticket.generation) {
            return Ok(false);
        }
        fs::rename(disk, ticket.folder.join(DISK))
            .with_context(|| format!("cannot write to {}", ticket.folder.display()))?;
        Ok(true)
    }

    /// Everything that is saved, sorted by project.
    pub fn list(&self) -> Result<Vec<Saved>> {
        let entries = match fs::read_dir(&self.folder) {
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
            entries => entries.with_context(|| format!("cannot read {}", self.folder.display()))?,
        };
        let mut found = Vec::new();
        for entry in entries {
            found.extend(saved(&entry?.path()));
        }
        found.sort_by(|a, b| a.project.cmp(&b.project));
        Ok(found)
    }

    /// Deletes the caches of a project, also for sessions that still run: these keep their copies, but cannot
    /// save them any more. Returns what was saved, or nothing if there is nothing to delete.
    pub fn delete(&self, project: &Path) -> Result<Option<Saved>> {
        let folder = self.of(project);
        if !folder.exists() {
            return Ok(None);
        }
        let _lock = self.lock()?;
        // Somebody else may have deleted it in the meantime.
        if !folder.exists() {
            return Ok(None);
        }
        let saved = saved(&folder).unwrap_or(Saved {
            project: project.to_owned(),
            space: 0,
        });
        // First, so that no session can bring them back, even if this is interrupted. Then what takes space.
        remove(&folder.join(GENERATION))?;
        remove(&folder.join(DISK))?;
        fs::remove_dir_all(&folder)
            .with_context(|| format!("cannot delete {}", folder.display()))?;
        Ok(Some(saved))
    }

    fn of(&self, project: &Path) -> PathBuf {
        let name = Sha256::digest(project.as_os_str().as_bytes());
        self.folder.join(format!("{name:x}"))
    }

    fn create(&self) -> Result<()> {
        if !self.folder.exists() {
            create_folder(&self.folder)?;
            // This only costs space in a backup.
            let _ = exclude_from_backups(&self.folder);
        }
        Ok(())
    }

    fn lock(&self) -> Result<File> {
        let path = self.folder.join(LOCK);
        let file = File::options()
            .create(true)
            .truncate(false)
            .write(true)
            .open(&path)
            .with_context(|| format!("cannot open {}", path.display()))?;
        let start = Instant::now();
        loop {
            match file.try_lock() {
                Ok(()) => return Ok(file),
                Err(TryLockError::WouldBlock) => {
                    ensure!(
                        start.elapsed() < LOCK_TIMEOUT,
                        "another hotdesk does not release {}",
                        path.display()
                    );
                    sleep(Duration::from_millis(5));
                }
                Err(TryLockError::Error(error)) => {
                    return Err(error).with_context(|| format!("cannot lock {}", path.display()));
                }
            }
        }
    }
}

/// It does not have to exist.
fn remove(file: &Path) -> Result<()> {
    match fs::remove_file(file) {
        Err(error) if error.kind() != ErrorKind::NotFound => {
            Err(error).with_context(|| format!("cannot delete {}", file.display()))
        }
        _ => Ok(()),
    }
}

fn create_folder(folder: &Path) -> Result<()> {
    DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(folder)
        .with_context(|| format!("cannot create {}", folder.display()))
}

/// Nothing if this is no project, or if nothing was saved for it.
fn saved(folder: &Path) -> Option<Saved> {
    let project = fs::read(folder.join(PROJECT)).ok()?;
    let metadata = folder.join(DISK).metadata().ok()?;
    Some(Saved {
        project: std::ffi::OsString::from_vec(project).into(),
        space: metadata.blocks() * 512,
    })
}

fn read_generation(folder: &Path) -> Option<String> {
    fs::read_to_string(folder.join(GENERATION))
        .ok()
        // It could be empty after a power failure.
        .filter(|generation| generation.len() == 32)
}

fn random() -> Result<String> {
    let mut bytes = [0; 16];
    File::open("/dev/urandom")?.read_exact(&mut bytes)?;
    Ok(format!("{:032x}", u128::from_ne_bytes(bytes)))
}

/// What `tmutil addexclusion` does, which takes a second.
#[cfg(target_os = "macos")]
fn exclude_from_backups(folder: &Path) -> rustix::io::Result<()> {
    // A property list with one string
    const VALUE: &[u8] = b"bplist00_\x10\x11com.apple.backupd\
        \x08\0\0\0\0\0\0\x01\x01\0\0\0\0\0\0\0\x01\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\x1c";
    rustix::fs::setxattr(
        folder,
        "com.apple.metadata:com_apple_backup_excludeItem",
        VALUE,
        rustix::fs::XattrFlags::empty(),
    )
}

#[cfg(not(target_os = "macos"))]
#[allow(clippy::unnecessary_wraps, reason = "the same as on macOS")]
fn exclude_from_backups(_: &Path) -> rustix::io::Result<()> {
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::thread;
    use tempfile::TempDir;

    const PROJECT_A: &str = "/work/a";

    struct Host {
        root: TempDir,
        caches: Caches,
    }

    fn host() -> Host {
        let root = tempfile::tempdir().unwrap();
        let caches = Caches::new(root.path().join("caches"));
        Host { root, caches }
    }

    impl Host {
        fn path(&self, name: &str) -> PathBuf {
            self.root.path().join(name)
        }

        /// Starts a session, whose disk gets this name.
        fn open(&self, project: &str, name: &str) -> Ticket {
            self.caches
                .open(Path::new(project), &self.path(name), Path::new("mke2fs"))
                .unwrap()
        }

        /// Ends a session that has written something to its disk.
        fn save(&self, ticket: &Ticket, name: &str, content: &str) -> bool {
            fs::write(self.path(name), content).unwrap();
            self.caches.save(ticket, &self.path(name)).unwrap()
        }

        /// What the next session finds.
        fn content(&self, project: &str) -> String {
            let path = self.path("next");
            self.open(project, "next");
            hotdesk_disk::finish(&path).unwrap();
            let is_new = path.metadata().unwrap().len() == SIZE;
            let content = if is_new {
                "new".to_owned()
            } else {
                fs::read_to_string(&path).unwrap()
            };
            fs::remove_file(path).unwrap();
            content
        }

        fn projects(&self) -> Vec<PathBuf> {
            let saved = self.caches.list().unwrap().into_iter();
            saved.map(|saved| saved.project).collect()
        }
    }

    #[test]
    fn the_last_session_wins() {
        let host = host();
        assert_eq!(host.projects(), [] as [PathBuf; 0]);
        let one = host.open(PROJECT_A, "1");
        hotdesk_disk::finish(&host.path("1")).unwrap();
        assert!(hotdesk_disk::is_clean(&host.path("1")).unwrap());
        let two = host.open(PROJECT_A, "2");
        // Nothing was saved yet.
        assert_eq!(host.projects(), [] as [PathBuf; 0]);
        assert!(host.save(&two, "2", "two"));
        assert_eq!(host.content(PROJECT_A), "two");
        assert!(host.save(&one, "1", "one"));
        assert!(!host.path("1").exists());
        assert_eq!(host.content(PROJECT_A), "one");

        // Other projects do not see it.
        assert_eq!(host.content("/work/b"), "new");
        assert_eq!(host.projects(), [Path::new(PROJECT_A)]);
        assert!(host.caches.list().unwrap()[0].space >= 512);
    }

    #[test]
    fn deleted_caches_do_not_come_back() {
        let host = host();
        assert_eq!(host.caches.delete(Path::new(PROJECT_A)).unwrap(), None);
        let first = host.open(PROJECT_A, "1");
        let old = host.open(PROJECT_A, "2");
        assert!(host.save(&first, "1", "one"));
        let deleted = host.caches.delete(Path::new(PROJECT_A)).unwrap().unwrap();
        assert_eq!(deleted.project, Path::new(PROJECT_A));
        assert!(deleted.space > 0);
        assert!(!host.save(&old, "2", "old"));
        assert_eq!(host.content(PROJECT_A), "new");

        // Also not if there are new ones
        let new = host.open(PROJECT_A, "3");
        assert!(host.save(&new, "3", "three"));
        assert!(!host.save(&old, "2", "old"));
        assert_eq!(host.content(PROJECT_A), "three");
        // A session that has not saved anything yet counts as well.
        host.caches.delete(Path::new(PROJECT_A)).unwrap();
        let running = host.open(PROJECT_A, "4");
        assert!(host.caches.delete(Path::new(PROJECT_A)).unwrap().is_some());
        assert!(!host.save(&running, "4", "four"));
    }

    #[test]
    fn an_interrupted_deletion_brings_nothing_back() {
        let host = host();
        let old = host.open(PROJECT_A, "1");
        assert!(host.save(&old, "1", "one"));
        // After the first step
        fs::remove_file(old.folder.join(GENERATION)).unwrap();
        assert!(!host.save(&old, "2", "two"));
        assert_eq!(host.projects(), [Path::new(PROJECT_A)]);
        // The next session does not use what is left, and deleting it again works too.
        assert_eq!(host.content(PROJECT_A), "new");
        assert_eq!(host.projects(), [] as [PathBuf; 0]);
        assert!(!host.save(&old, "2", "two"));
        fs::remove_file(old.folder.join(GENERATION)).unwrap();
        host.caches.delete(Path::new(PROJECT_A)).unwrap().unwrap();
        assert!(!old.folder.exists());
    }

    #[test]
    fn two_can_delete_at_once() {
        let host = host();
        host.open(PROJECT_A, "1");
        let lock = host.caches.lock().unwrap();
        let folder = host.caches.of(Path::new(PROJECT_A));
        thread::scope(|scope| {
            let second = scope.spawn(|| host.caches.delete(Path::new(PROJECT_A)));
            // It waits by now, and the first one is done.
            sleep(Duration::from_millis(50));
            fs::remove_dir_all(folder).unwrap();
            drop(lock);
            assert_eq!(second.join().unwrap().unwrap(), None);
        });
    }

    #[test]
    fn deleting_does_not_disturb_a_start() {
        let host = host();
        thread::scope(|scope| {
            for number in 0..4 {
                let host = &host;
                scope.spawn(move || {
                    for round in 0..10 {
                        let name = format!("{number}-{round}");
                        let ticket = host.open(PROJECT_A, &name);
                        assert!(host.path(&name).exists());
                        host.save(&ticket, &name, "content");
                        let _ = fs::remove_file(host.path(&name));
                        host.caches.delete(Path::new(PROJECT_A)).unwrap();
                    }
                });
            }
        });
        assert_eq!(host.projects(), [] as [PathBuf; 0]);
    }
}

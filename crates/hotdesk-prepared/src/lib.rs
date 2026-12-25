//! Keeps the disks that were prepared for a project, and deletes old ones.
//!
//! A disk is written once, by a VM that hotdesk started for this purpose. Sessions only get clones of
//! it. They do not depend on the original, so a disk can be deleted at any time.
//!
//! Each project has a folder of its own, and never sees the disks of another one:
//!
//!   <project>/lock          held while a disk is prepared
//!   <project>/work          files for that, only for the holder of the lock
//!   <project>/<number>/     one result, complete from the moment it has this name
//!     info                  what the caller wants to know about it. Its time is that of the last use
//!     root.img              missing if there was nothing to prepare

use std::{
    fs::{self, DirBuilder, File, FileTimes, TryLockError},
    io::{ErrorKind, Write},
    os::unix::{ffi::OsStrExt, fs::DirBuilderExt},
    path::{Path, PathBuf},
    thread::sleep,
    time::{Duration, Instant, SystemTime},
};

use anyhow::{Context, Result, ensure};
use sha2::{Digest, Sha256};

/// Results are deleted when nobody used them for this long.
const KEEP_UNUSED: Duration = Duration::from_hours(7 * 24);

/// Of each project, only the ones that were used last are kept. Branches and worktrees can need
/// different ones.
const KEEP_PER_PROJECT: usize = 4;

/// Whoever deletes old results holds a lock only for a moment, which is not worth mentioning.
const SHORT: Duration = Duration::from_millis(500);

const INFO: &str = "info";
const DISK: &str = "root.img";
const LOCK: &str = "lock";
const WORK: &str = "work";

/// The results for one project.
#[derive(Debug)]
pub struct Prepared {
    folder: PathBuf,
}

/// One result.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    folder: PathBuf,
    pub info: Vec<u8>,
    used: SystemTime,
}

/// The right to prepare something for a project. It ends when this is dropped, or with the process.
#[derive(Debug)]
pub struct Preparing<'a> {
    prepared: &'a Prepared,
    _lock: File,
}

impl Prepared {
    /// Uses a folder in `all`. The project's path tells it apart from others.
    pub fn open(all: &Path, project: &Path) -> Result<Self> {
        let name = format!("{:x}", Sha256::digest(project.as_os_str().as_bytes()));
        let folder = all.join(name);
        DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&folder)
            .with_context(|| format!("cannot create {}", folder.display()))?;
        Ok(Self { folder })
    }

    /// All results, and those that were used last first.
    pub fn entries(&self) -> Result<Vec<Entry>> {
        entries(&self.folder)
            .with_context(|| format!("cannot read what is stored in {}", self.folder.display()))
    }

    /// Waits until nobody else prepares something for this project. Calls `waiting` once if that takes
    /// long, and gives up soon after `stopped` returns true.
    pub fn lock(&self, waiting: &dyn Fn(), stopped: &dyn Fn() -> bool) -> Result<Preparing<'_>> {
        let start = Instant::now();
        let mut is_mentioned = false;
        let lock = loop {
            if let Some(lock) = try_lock(&self.folder)? {
                break lock;
            }
            ensure!(!stopped(), "interrupted");
            if !is_mentioned && start.elapsed() > SHORT {
                waiting();
                is_mentioned = true;
            }
            sleep(Duration::from_millis(20));
        };
        Ok(Preparing {
            prepared: self,
            _lock: lock,
        })
    }
}

impl Entry {
    /// The disk, which must only be read. There is none if there was nothing to prepare.
    pub fn disk(&self) -> Option<PathBuf> {
        Some(self.folder.join(DISK)).filter(|disk| disk.exists())
    }

    /// Remembers that it is still in use.
    pub fn touch(&self) -> Result<()> {
        let now = FileTimes::new().set_modified(SystemTime::now());
        File::open(self.folder.join(INFO))?.set_times(now)?;
        Ok(())
    }

    pub fn delete(&self) -> Result<()> {
        // Without this file, the rest does not count.
        for result in [
            fs::remove_file(self.folder.join(INFO)),
            fs::remove_dir_all(&self.folder),
        ] {
            // Somebody else may do the same.
            if let Err(error) = result
                && error.kind() != ErrorKind::NotFound
            {
                return Err(error)
                    .with_context(|| format!("cannot delete {}", self.folder.display()));
            }
        }
        Ok(())
    }
}

impl Preparing<'_> {
    /// An empty folder for files that are needed on the way. It is deleted when this is dropped, or by
    /// the next one who prepares something.
    pub fn work(&self) -> Result<PathBuf> {
        let work = self.prepared.folder.join(WORK);
        remove(&work)?;
        DirBuilder::new().mode(0o700).create(&work)?;
        Ok(work)
    }

    /// Moves the disk to the results. It has to be on the same volume.
    pub fn save(&self, disk: Option<&Path>, info: &[u8]) -> Result<Entry> {
        let new = self.work()?;
        if let Some(disk) = disk {
            // After a power failure, there must not be a finished name with half the content.
            File::open(disk)?.sync_all()?;
            fs::rename(disk, new.join(DISK))?;
        }
        let mut file = File::create_new(new.join(INFO))?;
        file.write_all(info)?;
        file.sync_all()?;
        let used = file.metadata()?.modified()?;

        let now = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH)?;
        let folder = self.prepared.folder.join(now.as_nanos().to_string());
        fs::rename(new, &folder)?;
        Ok(Entry {
            folder,
            info: info.to_vec(),
            used,
        })
    }
}

impl Drop for Preparing<'_> {
    fn drop(&mut self) {
        let _ = remove(&self.prepared.folder.join(WORK));
    }
}

/// Deletes results of all projects that were not used for a while, those of which a project has too
/// many, and what is left of a preparation that was killed. Projects for which something is prepared
/// have to wait for the next time.
pub fn clean(all: &Path) -> Result<()> {
    let projects = match fs::read_dir(all) {
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(()),
        projects => projects?,
    };
    for project in projects {
        let project = project?;
        if !project.file_type()?.is_dir() {
            continue;
        }
        let project = project.path();
        let Some(_lock) = try_lock(&project)? else {
            continue;
        };
        remove(&project.join(WORK))?;
        for (position, entry) in entries(&project)?.iter().enumerate() {
            let is_old = entry.used.elapsed().is_ok_and(|time| time > KEEP_UNUSED);
            if is_old || position >= KEEP_PER_PROJECT {
                entry.delete()?;
            }
        }
    }
    Ok(())
}

/// The lock of a project, unless somebody holds it.
fn try_lock(project: &Path) -> Result<Option<File>> {
    let path = project.join(LOCK);
    let lock = File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .open(&path)
        .with_context(|| format!("cannot open {}", path.display()))?;
    match lock.try_lock() {
        Ok(()) => Ok(Some(lock)),
        Err(TryLockError::WouldBlock) => Ok(None),
        Err(TryLockError::Error(error)) => {
            Err(error).with_context(|| format!("cannot lock {}", path.display()))
        }
    }
}

fn entries(project: &Path) -> Result<Vec<Entry>> {
    let mut entries = Vec::new();
    for entry in fs::read_dir(project)? {
        let folder = entry?.path();
        let is_result = folder
            .file_name()
            .is_some_and(|name| name.as_bytes().iter().all(u8::is_ascii_digit));
        let path = folder.join(INFO);
        // Somebody may be deleting it.
        if is_result
            && let Ok(info) = fs::read(&path)
            && let Ok(used) = path.metadata().and_then(|metadata| metadata.modified())
        {
            entries.push(Entry { folder, info, used });
        }
    }
    entries.sort_by(|a, b| (b.used, &b.folder).cmp(&(a.used, &a.folder)));
    Ok(entries)
}

fn remove(folder: &Path) -> Result<()> {
    match fs::remove_dir_all(folder) {
        Err(error) if error.kind() != ErrorKind::NotFound => {
            Err(error).with_context(|| format!("cannot delete {}", folder.display()))
        }
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        sync::atomic::{AtomicUsize, Ordering},
        thread,
    };
    use tempfile::TempDir;

    const NONE: [&str; 0] = [];

    fn open(all: &TempDir, project: &str) -> Prepared {
        Prepared::open(all.path(), Path::new(project)).unwrap()
    }

    fn lock(prepared: &Prepared) -> Preparing<'_> {
        prepared.lock(&|| {}, &|| false).unwrap()
    }

    /// Stores a result that was used this many days ago.
    fn save(prepared: &Prepared, info: &str, days: u64) -> Entry {
        let entry = lock(prepared).save(None, info.as_bytes()).unwrap();
        let used = SystemTime::now() - Duration::from_hours(24 * days);
        let file = File::open(entry.folder.join(INFO)).unwrap();
        file.set_modified(used).unwrap();
        entry
    }

    fn infos(prepared: &Prepared) -> Vec<String> {
        let entries = prepared.entries().unwrap().into_iter();
        entries
            .map(|entry| String::from_utf8(entry.info).unwrap())
            .collect()
    }

    #[test]
    fn results_belong_to_one_project() {
        let all = tempfile::tempdir().unwrap();
        let disk = all.path().join("disk");
        fs::write(&disk, "content").unwrap();
        let project = open(&all, "/a");
        let entry = lock(&project).save(Some(&disk), b"info").unwrap();
        assert!(!disk.exists());
        assert_eq!(fs::read(entry.disk().unwrap()).unwrap(), b"content");

        assert_eq!(infos(&open(&all, "/a")), ["info"]);
        assert_eq!(infos(&open(&all, "/b")), NONE);
        assert_eq!(infos(&open(&all, "/a/")), NONE);

        entry.delete().unwrap();
        entry.delete().unwrap();
        assert_eq!(infos(&project), NONE);
        assert_eq!(entry.disk(), None);
    }

    #[test]
    fn unfinished_work_is_no_result() {
        let all = tempfile::tempdir().unwrap();
        let project = open(&all, "/a");
        let preparing = lock(&project);
        let work = preparing.work().unwrap();
        fs::write(work.join(INFO), "half").unwrap();
        assert_eq!(infos(&project), NONE);
        // As if the process was killed
        assert!(
            preparing
                .work()
                .unwrap()
                .read_dir()
                .unwrap()
                .next()
                .is_none()
        );
        drop(preparing);
        assert!(!work.exists());

        // Half deleted
        let entry = save(&project, "info", 0);
        fs::remove_file(entry.folder.join(INFO)).unwrap();
        assert_eq!(infos(&project), NONE);
    }

    #[test]
    fn only_one_prepares_at_a_time() {
        let all = tempfile::tempdir().unwrap();
        let project = open(&all, "/a");
        let active = AtomicUsize::new(0);
        thread::scope(|scope| {
            for _ in 0..4 {
                scope.spawn(|| {
                    let _preparing = lock(&project);
                    assert_eq!(active.fetch_add(1, Ordering::SeqCst), 0);
                    sleep(Duration::from_millis(30));
                    active.fetch_sub(1, Ordering::SeqCst);
                });
            }
        });
        let _preparing = lock(&project);
        let waited = AtomicUsize::new(0);
        let waiting = || {
            waited.fetch_add(1, Ordering::SeqCst);
        };
        assert!(project.lock(&waiting, &|| true).is_err());
        assert_eq!(waited.load(Ordering::SeqCst), 0);
        // Others do not have to wait.
        drop(lock(&open(&all, "/b")));
    }

    #[test]
    fn leftovers_are_deleted_unless_they_are_in_use() {
        let all = tempfile::tempdir().unwrap();
        clean(&all.path().join("missing")).unwrap();
        let project = open(&all, "/a");
        let preparing = lock(&project);
        let work = preparing.work().unwrap();
        clean(all.path()).unwrap();
        assert!(work.exists());
        drop(preparing);
        // As if the process was killed
        fs::create_dir(&work).unwrap();
        clean(all.path()).unwrap();
        assert!(!work.exists());
    }

    #[test]
    fn old_and_too_many_results_are_deleted() {
        let all = tempfile::tempdir().unwrap();
        let (a, b) = (open(&all, "/a"), open(&all, "/b"));
        for days in [6, 1, 5, 3, 2, 4] {
            save(&a, &format!("{days}"), days);
        }
        save(&b, "old", 8);
        let used = save(&b, "used", 9);
        used.touch().unwrap();
        fs::write(all.path().join("other"), "").unwrap();
        clean(all.path()).unwrap();
        assert_eq!(infos(&a), ["1", "2", "3", "4"]);
        assert_eq!(infos(&b), ["used"]);
    }
}

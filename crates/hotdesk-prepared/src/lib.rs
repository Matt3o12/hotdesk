//! Keeps the disks that were prepared for a project, and deletes old ones.
//!
//! A disk is written once, by a VM that hotdesk started for this purpose. Sessions only get clones of
//! it. They do not depend on the original, so a disk can be deleted at any time.
//!
//! Each project has a folder of its own with the name `v1-<hash>`, see [`hotdesk_stored`], and never sees the disks of
//! another one:
//!
//!   <project>/project       the project's path. If it is not the right one, nothing in the folder counts
//!   <project>/lock          held while a disk is prepared
//!   <project>/work          files for that, only for the holder of the lock
//!   <project>/new           a result that is not complete, in the same way
//!   <project>/<number>/     one result, complete from the moment it has this name
//!     info                  what the caller wants to know about it. Its time is that of the last use
//!     root.img              missing if there was nothing to prepare

use std::{
    fs::{self, File, FileTimes, TryLockError},
    io::{ErrorKind, Write},
    os::unix::ffi::OsStrExt,
    path::{Path, PathBuf},
    thread::sleep,
    time::{Duration, Instant, SystemTime},
};

use anyhow::{Context, Result, ensure};
use hotdesk_stored::{Owner, create_folder, lock, open_lock};

/// Which results of a project [`clean`] leaves alone. Those that were used last come first.
#[derive(Debug, Clone, Copy)]
pub struct Keep {
    /// This many stay, however old they are.
    pub at_least: usize,
    pub at_most: usize,
    /// The others are deleted when nobody used them for this long.
    pub unused: Duration,
}

/// Whoever deletes old results holds a lock only for a moment, which is not worth mentioning.
const SHORT: Duration = Duration::from_millis(500);

/// For a folder that nobody else can use yet
const CLAIMING: Duration = Duration::from_secs(5);

const INFO: &str = "info";
const DISK: &str = "root.img";
const LOCK: &str = "lock";
const WORK: &str = "work";
const NEW: &str = "new";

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
        let owner = Owner::Project(project.to_owned());
        let folder = all.join(owner.name());
        let is_known = || anyhow::Ok(Owner::read(&folder)?.as_ref() == Some(&owner));
        if !is_known()? {
            create_folder(&folder)?;
            let _lock = lock(&folder.join(LOCK), CLAIMING)?;
            // Another hotdesk may have done this.
            if !is_known()? {
                for entry in entries(&folder)? {
                    entry.delete()?;
                }
                owner.write(&folder)?;
            }
        }
        Ok(Self { folder })
    }

    /// The same without changing anything. There is nothing if nobody has used the folder yet, or if it cannot be read.
    pub fn existing(all: &Path, project: &Path) -> Option<Self> {
        let owner = Owner::Project(project.to_owned());
        let folder = all.join(owner.name());
        (Owner::read(&folder).ok()?? == owner).then_some(Self { folder })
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
        self.set_used(SystemTime::now())
    }

    /// The same for another time, which decides how long it is kept.
    pub fn set_used(&self, time: SystemTime) -> Result<()> {
        let times = FileTimes::new().set_modified(time);
        File::open(self.folder.join(INFO))?.set_times(times)?;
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
        self.empty(WORK)
    }

    fn empty(&self, name: &str) -> Result<PathBuf> {
        let folder = self.prepared.folder.join(name);
        remove(&folder)?;
        create_folder(&folder)?;
        Ok(folder)
    }

    /// Moves the disk to the results. It has to be on the same volume, for example in [`Preparing::work`].
    pub fn save(&self, disk: Option<&Path>, info: &[u8]) -> Result<Entry> {
        let new = self.empty(NEW)?;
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
        for name in [WORK, NEW] {
            let _ = remove(&self.prepared.folder.join(name));
        }
    }
}

/// Deletes the results of all projects that nobody keeps, and what is left of a preparation that was killed.
/// Projects for which something is prepared have to wait for the next time. `is_needed` gets what the caller has stored
/// about a result, and can keep more of them.
pub fn clean(all: &Path, keep: &Keep, is_needed: &dyn Fn(&[u8]) -> bool) -> Result<()> {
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
        // Others are from another version, or damaged, or nobody can say whose they are.
        let owner = Owner::read(&project).ok().flatten();
        if owner.is_none_or(|owner| project != all.join(owner.name())) {
            continue;
        }
        let Some(_lock) = try_lock(&project)? else {
            continue;
        };
        remove(&project.join(WORK))?;
        remove(&project.join(NEW))?;
        for (position, entry) in entries(&project)?.iter().enumerate() {
            let is_old = entry.used.elapsed().is_ok_and(|time| time > keep.unused);
            let is_unused = position >= keep.at_most || is_old && position >= keep.at_least;
            if is_unused && !is_needed(&entry.info) {
                entry.delete()?;
            }
        }
    }
    Ok(())
}

/// The lock of a project, unless somebody holds it.
fn try_lock(project: &Path) -> Result<Option<File>> {
    let path = project.join(LOCK);
    let lock = open_lock(&path)?;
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
    const KEEP: Keep = Keep {
        at_least: 0,
        at_most: 4,
        unused: Duration::from_hours(7 * 24),
    };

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

        // It can also come from the folder for work.
        let work = {
            let preparing = lock(&project);
            let disk = preparing.work().unwrap().join("disk");
            fs::write(&disk, "work").unwrap();
            preparing.save(Some(&disk), b"work").unwrap()
        };
        assert_eq!(fs::read(work.disk().unwrap()).unwrap(), b"work");
        work.delete().unwrap();

        assert_eq!(infos(&open(&all, "/a")), ["info"]);
        assert_eq!(infos(&open(&all, "/b")), NONE);
        assert_eq!(infos(&open(&all, "/a/")), NONE);

        entry.delete().unwrap();
        entry.delete().unwrap();
        assert_eq!(infos(&project), NONE);
        assert_eq!(entry.disk(), None);
    }

    #[test]
    fn a_folder_that_belongs_to_somebody_else_does_not_count() {
        let all = tempfile::tempdir().unwrap();
        for stored in ["/b", ""] {
            let project = open(&all, "/a");
            save(&project, "info", 9);
            fs::write(project.folder.join("project"), stored).unwrap();
            assert!(Prepared::existing(all.path(), Path::new("/a")).is_none());
            clean(all.path(), &KEEP, &|_| false).unwrap();
            assert_eq!(infos(&project), ["info"]);
            assert_eq!(infos(&open(&all, "/a")), NONE);
            assert!(Prepared::existing(all.path(), Path::new("/a")).is_some());
        }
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
        clean(&all.path().join("missing"), &KEEP, &|_| false).unwrap();
        let project = open(&all, "/a");
        let preparing = lock(&project);
        let work = preparing.work().unwrap();
        clean(all.path(), &KEEP, &|_| false).unwrap();
        assert!(work.exists());
        drop(preparing);
        // As if the process was killed
        fs::create_dir(&work).unwrap();
        clean(all.path(), &KEEP, &|_| false).unwrap();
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
        clean(all.path(), &KEEP, &|_| false).unwrap();
        assert_eq!(infos(&a), ["1", "2", "3", "4"]);
        assert_eq!(infos(&b), ["used"]);

        save(&b, "older", 8);
        let used = File::open(used.folder.join(INFO)).unwrap();
        used.set_modified(SystemTime::UNIX_EPOCH).unwrap();
        let keep = Keep {
            at_least: 1,
            ..KEEP
        };
        clean(all.path(), &keep, &|_| false).unwrap();
        assert_eq!(infos(&b), ["older"]);

        clean(all.path(), &KEEP, &|info| info == b"older").unwrap();
        assert_eq!(infos(&b), ["older"]);
        clean(all.path(), &KEEP, &|_| false).unwrap();
        assert_eq!(infos(&b), NONE);
    }
}

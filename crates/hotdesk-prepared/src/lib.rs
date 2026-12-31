//! Keeps the disks that were prepared for a project, and deletes old ones.
//!
//! A disk is written once, by a VM that hotdesk started for this purpose. Sessions only get clones of
//! it. They do not depend on the original, so a disk can be deleted at any time.
//!
//! Each project has a folder of its own with the name `v<version>-<hash>`, see [`hotdesk_stored`], and never sees the
//! disks of another one:
//!
//!   <project>/project       the project's path, or `address` for a flake on a server. If it is not the right one,
//!                           nothing in the folder counts
//!   <project>/lock          held while a disk is prepared
//!   <project>/<origin>      where the content comes from, if the caller has fixed that. Stays without any result, and
//!                           a newer version takes it over
//!   <project>/work          files for that, only for the holder of the lock
//!   <project>/new           a result that is not complete, in the same way
//!   <project>/<number>/     one result, complete from the moment it has this name
//!     <info>                what the caller wants to know about it. Its time is that of the last use, and whoever uses
//!                           the result can hold a shared lock on it
//!     <disk>                missing if there was nothing to prepare
//!
//! The version, and the names of the origin and of the last two files, are up to the caller, see [`Store`].

use std::{
    fs::{self, File},
    io::{ErrorKind, Write},
    os::unix::{ffi::OsStrExt, fs::MetadataExt},
    path::{Path, PathBuf},
    thread::sleep,
    time::{Duration, Instant, SystemTime},
};

use anyhow::{Context, Result, ensure};
use hotdesk_stored::{
    InUse, Owner, create_folder, is_used, read, remove_file, try_lock, wait_for_lock, write,
};
use tracing::debug;

/// Where results of one kind are
#[derive(Debug, Clone)]
pub struct Store {
    pub folder: PathBuf,
    /// Of what is on the disks and in the information about them. Results with another one do not count, and [`clean`]
    /// deletes those with a lower one.
    pub version: u32,
    /// The names of the two files
    pub info: &'static str,
    pub disk: &'static str,
    /// The name of the file with the origin
    pub origin: &'static str,
}

/// Chooses the results of a project that nobody needs. Those that were used last come first.
pub type Outdated<'a> = dyn for<'b> Fn(&'b [Entry]) -> Vec<&'b Entry> + 'a;

/// Whoever deletes old results holds a lock only for a moment, which is not worth mentioning.
const SHORT: Duration = Duration::from_millis(500);

/// For a folder that nobody else can use yet
const CLAIMING: Duration = Duration::from_secs(5);

/// Nothing that describes an origin is longer.
const MAX_ORIGIN: u64 = 64 << 10;

const LOCK: &str = "lock";
const WORK: &str = "work";
const NEW: &str = "new";

/// The results for one project.
#[derive(Debug)]
pub struct Prepared {
    store: Store,
    folder: PathBuf,
}

/// One result.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    folder: PathBuf,
    info_file: PathBuf,
    disk_file: PathBuf,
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
    pub fn open(store: &Store, owner: &Owner) -> Result<Self> {
        let folder = store.folder_of(owner);
        let is_known = || anyhow::Ok(Owner::read(&folder)?.as_ref() == Some(owner));
        let path = folder.join(LOCK);
        let start = Instant::now();
        while !is_known()? {
            create_folder(&folder)?;
            let Some(_lock) = try_lock(&path)? else {
                // Whoever holds it can write the owner at any moment, and then keep it for minutes to prepare something.
                ensure!(
                    start.elapsed() < CLAIMING,
                    "another hotdesk does not release {}",
                    path.display()
                );
                sleep(Duration::from_millis(20));
                continue;
            };
            // Another hotdesk may have done this.
            if !is_known()? {
                for entry in store.entries(&folder)? {
                    entry.delete()?;
                }
                let origin = folder.join(store.origin);
                match store.earlier_origin(owner)? {
                    Some(content) => write(&origin, &content)?,
                    None => remove_file(&origin)?,
                }
                owner.write(&folder)?;
            }
            break;
        }
        Ok(Self {
            store: store.clone(),
            folder,
        })
    }

    /// The same without changing anything. There is nothing if nobody has used the folder yet, or if it cannot be read.
    pub fn existing(store: &Store, owner: &Owner) -> Option<Self> {
        let folder = store.folder_of(owner);
        (Owner::read(&folder).ok()?? == *owner).then(|| Self {
            store: store.clone(),
            folder,
        })
    }

    /// The caller can keep other files in there, whose names are not those above.
    pub fn folder(&self) -> &Path {
        &self.folder
    }

    /// All results, and those that were used last first.
    pub fn entries(&self) -> Result<Vec<Entry>> {
        self.store
            .entries(&self.folder)
            .with_context(|| format!("cannot read what is stored in {}", self.folder.display()))
    }

    /// What [`Preparing::set_origin`] has stored
    pub fn origin(&self) -> Result<Option<Vec<u8>>> {
        read(&self.folder.join(self.store.origin), MAX_ORIGIN)
    }

    /// Waits until nobody else prepares something for this project. Calls `waiting` once if that takes
    /// long, and gives up soon after `stopped` returns true.
    pub fn lock(&self, waiting: &dyn Fn(), stopped: &dyn Fn() -> bool) -> Result<Preparing<'_>> {
        let lock = wait_for_lock(
            &self.folder.join(LOCK),
            File::try_lock,
            SHORT,
            waiting,
            stopped,
        )?;
        Ok(Preparing {
            prepared: self,
            _lock: lock,
        })
    }
}

impl Entry {
    /// Tells it apart from others of the same project. A newer one has a name that comes later.
    pub fn name(&self) -> &str {
        let name = self.folder.file_name().and_then(|name| name.to_str());
        name.unwrap_or_default()
    }

    /// The disk, which must only be read. There is none if there was nothing to prepare.
    pub fn disk(&self) -> Option<PathBuf> {
        Some(self.disk_file.clone()).filter(|disk| disk.exists())
    }

    /// When it was stored, which its folder is named after.
    pub fn stored(&self) -> Option<SystemTime> {
        let nanoseconds = self.folder.file_name()?.to_str()?.parse().ok()?;
        SystemTime::UNIX_EPOCH.checked_add(Duration::from_nanos(nanoseconds))
    }

    /// Remembers that it is still in use.
    pub fn touch(&self) -> Result<()> {
        self.set_used(SystemTime::now())
    }

    /// The same for another time, which decides how long it is kept.
    pub fn set_used(&self, time: SystemTime) -> Result<()> {
        File::open(&self.info_file)?.set_modified(time)?;
        Ok(())
    }

    /// The same, and nobody [`delete`]s it as unused until the result is dropped.
    pub fn hold(&self) -> Result<InUse> {
        InUse::begin(&self.info_file)
    }

    /// Whether somebody holds it at this moment
    pub fn is_held(&self) -> bool {
        is_used(&self.info_file)
    }

    /// When it was used for the last time
    pub fn used(&self) -> SystemTime {
        self.used
    }

    /// How much it takes on the host, in bytes
    pub fn space(&self) -> u64 {
        let files = [&self.info_file, &self.disk_file].into_iter();
        let blocks = files.filter_map(|file| Some(file.metadata().ok()?.blocks()));
        blocks.sum::<u64>() * 512
    }

    /// How long ago that was
    pub fn unused(&self) -> Duration {
        self.used.elapsed().unwrap_or_default()
    }

    pub fn delete(&self) -> Result<()> {
        debug!("deleting {}", self.folder.display());
        // Without this file, the rest does not count.
        for result in [
            fs::remove_file(&self.info_file),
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

    /// Stores where the content comes from from now on.
    pub fn set_origin(&self, origin: &[u8]) -> Result<()> {
        let Prepared { store, folder } = self.prepared;
        write(&folder.join(store.origin), origin)
    }

    /// Moves the disk to the results. It has to be on the same volume, for example in [`Preparing::work`].
    pub fn save(&self, disk: Option<&Path>, info: &[u8]) -> Result<Entry> {
        let store = &self.prepared.store;
        let new = self.empty(NEW)?;
        if let Some(disk) = disk {
            // After a power failure, there must not be a finished name with half the content.
            File::open(disk)?.sync_all()?;
            fs::rename(disk, new.join(store.disk))?;
        }
        let mut file = File::create_new(new.join(store.info))?;
        file.write_all(info)?;
        file.sync_all()?;
        let used = file.metadata()?.modified()?;

        let now = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH)?;
        let folder = self.prepared.folder.join(now.as_nanos().to_string());
        fs::rename(new, &folder)?;
        Ok(store.entry(folder, info.to_vec(), used))
    }
}

impl Drop for Preparing<'_> {
    fn drop(&mut self) {
        for name in [WORK, NEW] {
            let _ = remove(&self.prepared.folder.join(name));
        }
    }
}

/// Deletes the results of all projects that nobody needs, those in an older format, and what is left of a preparation
/// that was killed. Projects for which something is prepared have to wait for the next time.
pub fn clean(store: &Store, outdated: &Outdated) -> Result<()> {
    for (project, owner) in store.projects()? {
        let is_old = project != store.folder_of(&owner);
        let Some(_lock) = try_lock(&project.join(LOCK))? else {
            continue;
        };
        if is_old {
            // The new version takes it over from there.
            if project.join(store.origin).exists() {
                Prepared::open(store, &owner)?;
            }
            remove(&project)?;
            continue;
        }
        remove(&project.join(WORK))?;
        remove(&project.join(NEW))?;
        // Without this file, somebody was interrupted while deleting the rest.
        for folder in results(&project)? {
            if matches!(folder.join(store.info).try_exists(), Ok(false)) {
                remove(&folder)?;
            }
        }
        for entry in outdated(&store.entries(&project)?) {
            entry.delete()?;
        }
    }
    Ok(())
}

/// The results of all projects in the current format. Changes nothing.
pub fn all(store: &Store) -> Result<Vec<(Owner, Vec<Entry>)>> {
    let mut all = Vec::new();
    for (project, owner) in store.projects()? {
        if project == store.folder_of(&owner) {
            all.push((owner, store.entries(&project)?));
        }
    }
    Ok(all)
}

/// How much these results take on the host, in bytes
pub fn space(results: &[(Owner, Vec<Entry>)]) -> u64 {
    let entries = results.iter().flat_map(|(_, entries)| entries);
    entries.map(Entry::space).sum()
}

/// When the origin of the owner's results was stored. It can be there without any result.
pub fn origin_time(store: &Store, owner: &Owner) -> Option<SystemTime> {
    let origin = store.folder_of(owner).join(store.origin);
    origin.symlink_metadata().ok()?.modified().ok()
}

/// Deletes the results of a project for which `is_wanted` returns true. Returns how much they took, in bytes. Does nothing
/// and returns nothing if something is being prepared for it.
pub fn delete(
    store: &Store,
    owner: &Owner,
    is_wanted: &dyn Fn(&Entry) -> bool,
) -> Result<Option<u64>> {
    delete_and(store, owner, is_wanted, false)
}

/// The same for all results and their origin
pub fn forget(store: &Store, owner: &Owner) -> Result<Option<u64>> {
    delete_and(store, owner, &|_| true, true)
}

fn delete_and(
    store: &Store,
    owner: &Owner,
    is_wanted: &dyn Fn(&Entry) -> bool,
    has_origin: bool,
) -> Result<Option<u64>> {
    let project = store.folder_of(owner);
    if Owner::read(&project)?.as_ref() != Some(owner) {
        return Ok(Some(0));
    }
    let Some(_lock) = try_lock(&project.join(LOCK))? else {
        return Ok(None);
    };
    let mut space = 0;
    for entry in store
        .entries(&project)?
        .iter()
        .filter(|entry| is_wanted(entry))
    {
        space += entry.space();
        entry.delete()?;
    }
    if has_origin {
        remove_file(&project.join(store.origin))?;
    }
    Ok(Some(space))
}

impl Store {
    fn folder_of(&self, owner: &Owner) -> PathBuf {
        self.folder.join(owner.name_in(self.version))
    }

    /// From the newest one of the older versions that has it
    fn earlier_origin(&self, owner: &Owner) -> Result<Option<Vec<u8>>> {
        for version in (1..self.version).rev() {
            let folder = self.folder.join(owner.name_in(version));
            if Owner::read(&folder)?.as_ref() == Some(owner)
                && let Some(origin) = read(&folder.join(self.origin), MAX_ORIGIN)?
            {
                return Ok(Some(origin));
            }
        }
        Ok(None)
    }

    /// The folders of all projects, in this format and in older ones
    fn projects(&self) -> Result<Vec<(PathBuf, Owner)>> {
        let projects = match fs::read_dir(&self.folder) {
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
            projects => projects?,
        };
        let mut found = Vec::new();
        for project in projects {
            let project = project?;
            if !project.file_type()?.is_dir() {
                continue;
            }
            let project = project.path();
            // Others are from a newer version, or damaged, or nobody can say whose they are.
            let Some(owner) = Owner::read(&project).ok().flatten() else {
                continue;
            };
            let is_in = |version| project == self.folder.join(owner.name_in(version));
            if (1..=self.version).any(is_in) {
                found.push((project, owner));
            }
        }
        Ok(found)
    }

    fn entry(&self, folder: PathBuf, info: Vec<u8>, used: SystemTime) -> Entry {
        Entry {
            info_file: folder.join(self.info),
            disk_file: folder.join(self.disk),
            folder,
            info,
            used,
        }
    }

    fn entries(&self, project: &Path) -> Result<Vec<Entry>> {
        let mut entries = Vec::new();
        for folder in results(project)? {
            let path = folder.join(self.info);
            // Somebody may be deleting it.
            if let Ok(info) = fs::read(&path)
                && let Ok(used) = path.metadata().and_then(|metadata| metadata.modified())
            {
                entries.push(self.entry(folder, info, used));
            }
        }
        entries.sort_by(|a, b| (b.used, &b.folder).cmp(&(a.used, &a.folder)));
        Ok(entries)
    }
}

/// The folders of all results, also of those that are not complete any more. Behind a link is nothing that was stored here.
fn results(project: &Path) -> Result<Vec<PathBuf>> {
    let mut results = Vec::new();
    for entry in fs::read_dir(project)? {
        let entry = entry?;
        let is_number = entry.file_name().as_bytes().iter().all(u8::is_ascii_digit);
        if is_number && entry.file_type()?.is_dir() {
            results.push(entry.path());
        }
    }
    Ok(results)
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
        os::unix::fs::symlink,
        sync::atomic::{AtomicUsize, Ordering},
        thread,
    };
    use tempfile::TempDir;

    const NONE: [&str; 0] = [];
    const INFO: &str = "info";

    fn store(all: &TempDir) -> Store {
        Store {
            folder: all.path().to_owned(),
            version: 2,
            info: INFO,
            disk: "disk",
            origin: "origin",
        }
    }

    fn open(all: &TempDir, project: &str) -> Prepared {
        Prepared::open(&store(all), &Owner::Project(project.into())).unwrap()
    }

    fn clean(all: &TempDir) {
        super::clean(&store(all), &|_| Vec::new()).unwrap();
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
        let age = entry.stored().unwrap().elapsed().unwrap();
        assert!(age < Duration::from_mins(1));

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
    fn a_folder_can_be_opened_while_the_first_one_already_prepares_something() {
        let all = tempfile::tempdir().unwrap();
        let owner = Owner::Project("/a".into());
        let folder = store(&all).folder_of(&owner);
        create_folder(&folder).unwrap();
        // The other one has not written yet whom the folder belongs to, and does not release the lock afterwards.
        let _lock = try_lock(&folder.join(LOCK)).unwrap().unwrap();
        thread::scope(|scope| {
            let opened = scope.spawn(|| Prepared::open(&store(&all), &owner));
            sleep(Duration::from_millis(100));
            assert!(!opened.is_finished());
            owner.write(&folder).unwrap();
            opened.join().unwrap().unwrap();
        });
    }

    #[test]
    fn a_folder_that_belongs_to_somebody_else_does_not_count() {
        let all = tempfile::tempdir().unwrap();
        for stored in ["/b", ""] {
            let project = open(&all, "/a");
            save(&project, "info", 9);
            fs::write(project.folder.join("project"), stored).unwrap();
            assert!(Prepared::existing(&store(&all), &Owner::Project("/a".into())).is_none());
            clean(&all);
            assert_eq!(infos(&project), ["info"]);
            assert_eq!(infos(&open(&all, "/a")), NONE);
            assert!(Prepared::existing(&store(&all), &Owner::Project("/a".into())).is_some());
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
        let missing = Store {
            folder: all.path().join("missing"),
            ..store(&all)
        };
        super::clean(&missing, &|_| panic!("there is nothing")).unwrap();
        let project = open(&all, "/a");
        let preparing = lock(&project);
        let work = preparing.work().unwrap();
        clean(&all);
        assert!(work.exists());
        drop(preparing);
        // As if the process was killed
        fs::create_dir(&work).unwrap();
        clean(&all);
        assert!(!work.exists());
    }

    #[test]
    fn the_caller_decides_about_each_project() {
        let all = tempfile::tempdir().unwrap();
        let (a, b) = (open(&all, "/a"), open(&all, "/b"));
        for days in [3, 1, 2] {
            save(&a, &format!("{days}"), days);
        }
        save(&b, "old", 8);
        save(&b, "used", 9).touch().unwrap();
        fs::write(all.path().join("other"), "").unwrap();
        super::clean(&store(&all), &|entries| {
            assert!(entries.is_sorted_by_key(Entry::unused));
            entries.iter().skip(2).collect()
        })
        .unwrap();
        assert_eq!(infos(&a), ["1", "2"]);
        assert_eq!(infos(&b), ["used", "old"]);
    }

    #[test]
    fn older_formats_are_deleted_unless_they_are_in_use() {
        let all = tempfile::tempdir().unwrap();
        let versions = [1, 2, 3].map(|version| {
            let store = Store {
                version,
                ..store(&all)
            };
            let prepared = Prepared::open(&store, &Owner::Project("/a".into())).unwrap();
            save(&prepared, "info", 0);
            prepared
        });
        let left = || versions.each_ref().map(|prepared| prepared.folder.exists());
        let preparing = lock(&versions[0]);
        clean(&all);
        assert_eq!(left(), [true; 3]);
        drop(preparing);
        // Nobody knows whose this is.
        let unknown = all.path().join(format!("v1-{}", "0".repeat(64)));
        fs::create_dir(&unknown).unwrap();
        clean(&all);
        assert_eq!(left(), [false, true, true]);
        assert!(unknown.exists());
        assert_eq!(infos(&versions[1]), ["info"]);
    }

    #[test]
    fn only_what_is_wanted_is_deleted() {
        let all = tempfile::tempdir().unwrap();
        let (one, two) = (open(&all, "/a"), open(&all, "/b"));
        for info in ["1", "2", "3"] {
            save(&one, info, 1);
        }
        save(&two, "1", 1);
        let owner = Owner::Project("/a".into());
        let is_wanted = |entry: &Entry| entry.info != b"2";
        let found = |project: &str| {
            let owner = Owner::Project(project.into());
            let all = super::all(&store(&all)).unwrap().into_iter();
            all.filter(|(other, _)| *other == owner)
                .map(|(_, entries)| entries.len())
                .sum::<usize>()
        };
        {
            let _lock = lock(&one);
            assert_eq!(delete(&store(&all), &owner, &is_wanted).unwrap(), None);
        }
        assert_eq!((found("/a"), found("/b")), (3, 1));
        let deleted = delete(&store(&all), &owner, &is_wanted).unwrap();
        assert!(deleted.unwrap() > 0);
        assert_eq!((infos(&one), found("/b")), (vec!["2".to_owned()], 1));
        let missing = Owner::Project("/c".into());
        let deleted = delete(&store(&all), &missing, &|_| true).unwrap();
        assert_eq!(deleted, Some(0));
    }

    #[test]
    fn a_link_is_no_result() {
        let all = tempfile::tempdir().unwrap();
        let elsewhere = tempfile::tempdir().unwrap();
        fs::write(elsewhere.path().join(INFO), "info").unwrap();
        let prepared = open(&all, "/a");
        symlink(elsewhere.path(), prepared.folder.join("1")).unwrap();
        assert_eq!(infos(&prepared), NONE);
        delete(&store(&all), &Owner::Project("/a".into()), &|_| true).unwrap();
        clean(&all);
        assert!(elsewhere.path().join(INFO).exists());
    }

    #[test]
    fn an_interrupted_deletion_is_finished() {
        let all = tempfile::tempdir().unwrap();
        let prepared = open(&all, "/a");
        let (half, kept) = (save(&prepared, "1", 0), save(&prepared, "2", 0));
        fs::write(&half.disk_file, "large").unwrap();
        fs::remove_file(&half.info_file).unwrap();
        clean(&all);
        assert!(!half.folder.exists());
        assert!(kept.folder.exists());
    }

    #[test]
    fn whoever_uses_a_result_can_say_so() {
        let all = tempfile::tempdir().unwrap();
        let entry = save(&open(&all, "/a"), "info", 9);
        assert!(!entry.is_held());
        let held = entry.hold().unwrap();
        assert!(entry.is_held());
        let project = open(&all, "/a");
        let used = project.entries().unwrap();
        assert!(
            used.iter()
                .all(|entry| entry.unused() < Duration::from_hours(1))
        );
        drop(held);
        assert!(!entry.is_held());
        entry.delete().unwrap();
        assert!(entry.hold().is_err());
    }

    #[test]
    fn the_origin_stays_until_it_is_deleted() {
        let all = tempfile::tempdir().unwrap();
        let owner = Owner::Address("github:a/b".to_owned());
        let older = Store {
            version: 1,
            ..store(&all)
        };
        let prepared = Prepared::open(&older, &owner).unwrap();
        assert_eq!(prepared.origin().unwrap(), None);
        lock(&prepared).set_origin(b"first").unwrap();
        save(&prepared, "a", 0);

        // Nobody has used it since the version has changed.
        clean(&all);
        assert!(!older.folder_of(&owner).exists());
        let prepared = Prepared::existing(&store(&all), &owner).unwrap();
        assert_eq!(infos(&prepared), NONE);
        assert_eq!(prepared.origin().unwrap().unwrap(), b"first");

        save(&prepared, "b", 0);
        assert!(delete(&store(&all), &owner, &|_| true).unwrap().is_some());
        clean(&all);
        assert_eq!(infos(&prepared), NONE);
        assert!(origin_time(&store(&all), &owner).is_some());
        {
            let _lock = lock(&prepared);
            assert_eq!(forget(&store(&all), &owner).unwrap(), None);
        }
        assert!(forget(&store(&all), &owner).unwrap().is_some());
        assert_eq!(prepared.origin().unwrap(), None);
        assert_eq!(origin_time(&store(&all), &owner), None);
    }
}

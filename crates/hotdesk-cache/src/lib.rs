//! Keeps the caches of projects between sessions.
//!
//! All caches with the same owner are on one disk. A session gets a clone of it, which replaces the saved one at the
//! end. The host never looks at what is on it, because an agent decides about that.
//!
//! An owner's folder is `v1-<hash>`, see [`hotdesk_stored`]. If somebody else is in it, it is replaced.
//!
//!   lock                     held for a moment by whoever uses the rest
//!   <owner>/project          the project's path. Missing if several projects can share the disk
//!   <owner>/worktree         the path of the worktree, if it belongs to a single one
//!   <owner>/service          the name of the service, if it has stored what is on the disk
//!   <owner>/key              what the projects that share the disk have in common
//!   <owner>/used             its time is that of the last start of a session with it, which holds a lock on it
//!   <owner>/generation       changes when the caches are deleted
//!   <owner>/copy.img         the disk, missing until a session has saved one
//!
//! What Nix has built is not on a disk, but in a folder that all sessions of a project use at the same time:
//!
//!   <owner>/builds           see `hotdesk-builds`. There is no generation and no disk then

mod place;

use std::{
    fs::{self, File},
    io::Read,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    time::{Duration, SystemTime},
};

use anyhow::{Context, Result};
use hotdesk_builds::Builds;
use hotdesk_stored::{InUse, create_folder, entries, is_used, lock, open_lock, remove_file};

pub use crate::place::{Places, rule};
pub use hotdesk_stored::Owner;

/// It cannot grow later. This only limits what a project can have at once, because space is only used for
/// what is written.
const SIZE: u64 = 256 << 30;

/// Nobody holds the lock for long.
const LOCK_TIMEOUT: Duration = Duration::from_secs(5);

const LOCK: &str = "lock";
const USED: &str = "used";
const GENERATION: &str = "generation";
const DISK: &str = "copy.img";
const BUILDS: &str = "builds";

/// All caches, in one folder.
#[derive(Debug, Clone)]
pub struct Caches {
    folder: PathBuf,
}

/// The right to replace the caches of an owner. It ends when they are deleted.
#[derive(Debug)]
pub struct Ticket {
    folder: PathBuf,
    generation: String,
    _in_use: InUse,
}

/// The caches of one owner.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Saved {
    pub owner: Owner,
    /// The space that they use on the host, in bytes. Nothing if a session could have saved some, but has not.
    pub space: Option<u64>,
    /// When a session has started with them or saved them for the last time
    pub used: SystemTime,
    /// Whether a session runs with them
    pub is_used: bool,
}

/// A disk that is replaced or deleted while this keeps it open. The system only frees its space afterwards, which can take
/// many seconds for a large one. All sessions would have to wait for that if somebody still held the lock.
#[derive(Debug)]
struct Old(
    #[cfg_attr(not(test), expect(dead_code, reason = "the space is freed with it"))] Option<File>,
);

impl Old {
    /// There does not have to be one.
    fn of(disk: &Path) -> Self {
        Self(File::open(disk).ok())
    }
}

impl Caches {
    /// The folder does not have to exist.
    pub fn new(folder: PathBuf) -> Self {
        Self { folder }
    }

    /// Creates a disk for a session: a copy of what was saved last, or an empty one. The target has to be on
    /// the same volume. If new worktrees start with a copy of this one, a new worktree gets what was saved last for any
    /// other one of the project, see [`Owner::Worktree`]. A worktree is not new if it has saved other caches.
    pub fn open(&self, owner: &Owner, target: &Path, mke2fs: &Path) -> Result<Ticket> {
        self.create()?;
        let lock = self.lock()?;
        let folder = self.of(owner);
        claim(&folder, owner)?;
        let in_use = use_folder(&folder)?;
        let generation = if let Some(generation) = read_generation(&folder) {
            generation
        } else {
            // Left behind if deleting was interrupted
            remove_file(&folder.join(DISK))?;
            let generation = random()?;
            fs::write(folder.join(GENERATION), &generation)?;
            generation
        };
        let mut disk = Some(folder.join(DISK)).filter(|disk| disk.exists());
        if disk.is_none() && self.is_new(owner) {
            disk = self.newest_copied(owner.project())?;
        }
        if let Some(disk) = disk {
            // Nobody can delete or replace it until this is done.
            hotdesk_disk::clone(&disk, target)?;
        } else {
            drop(lock);
            hotdesk_disk::create(target, SIZE, mke2fs)?;
        }
        Ok(Ticket {
            folder,
            generation,
            _in_use: in_use,
        })
    }

    /// Replaces what was saved with this disk, and moves it for that. It has to be a plain image, and complete,
    /// also after a power failure. Returns false if the caches were deleted since the ticket was given out.
    pub fn save(&self, ticket: &Ticket, disk: &Path) -> Result<bool> {
        Ok(self.replace(ticket, disk)?.is_some())
    }

    /// Returns nothing if the caches were deleted, and otherwise the disk that was there before.
    fn replace(&self, ticket: &Ticket, disk: &Path) -> Result<Option<Old>> {
        let _lock = self.lock()?;
        if read_generation(&ticket.folder).as_ref() != Some(&ticket.generation) {
            return Ok(None);
        }
        // Tells which one was saved last.
        File::open(disk)?.set_modified(SystemTime::now())?;
        let saved = ticket.folder.join(DISK);
        let old = Old::of(&saved);
        fs::rename(disk, saved)
            .with_context(|| format!("cannot write to {}", ticket.folder.display()))?;
        Ok(Some(old))
    }

    /// The folder that all sessions of this owner share. It does not have to exist.
    pub fn builds(&self, owner: &Owner) -> Builds {
        Builds::new(self.of(owner).join(BUILDS))
    }

    /// Makes this folder known, so that it can be listed and deleted. It is in use as long as the second result exists.
    pub fn create_builds(&self, owner: &Owner) -> Result<(Builds, InUse)> {
        self.create()?;
        let _lock = self.lock()?;
        let folder = self.of(owner);
        claim(&folder, owner)?;
        Ok((self.builds(owner), use_folder(&folder)?))
    }

    /// Everything that is saved, or could be: first what several projects can share, then sorted by project.
    pub fn list(&self) -> Result<Vec<Saved>> {
        let mut found = Vec::new();
        for (folder, owner) in self.folders()? {
            found.push(saved(&folder, owner));
        }
        found.sort_by(|a, b| (a.owner.project(), &a.owner).cmp(&(b.owner.project(), &b.owner)));
        Ok(found)
    }

    /// The worktrees of a project that have caches, or had a session that could save some.
    pub fn worktrees(&self, project: &Path) -> Result<Vec<Owner>> {
        let is_worktree = |owner: &Owner| {
            matches!(owner, Owner::Worktree { .. }) && owner.project() == Some(project)
        };
        let folders = self.folders()?.into_iter();
        let owners = folders.map(|(_, owner)| owner);
        Ok(owners.filter(is_worktree).collect())
    }

    /// Deletes all caches whose owner matches, also for sessions that still run: these keep their copies, but cannot
    /// save them any more. They can add to what Nix has built again. Returns what was saved for them, if anything.
    pub fn delete(&self, matches: impl Fn(&Owner) -> bool) -> Result<Vec<Saved>> {
        self.delete_if(|_, owner| matches(owner))
    }

    /// The same for these owners, but leaves alone what somebody uses, or has used since they were [`Caches::list`]ed.
    pub fn delete_unused(&self, listed: &[Saved]) -> Result<Vec<Saved>> {
        self.delete_if(|folder, owner| {
            let mut listed = listed.iter();
            listed.any(|saved| saved.owner == *owner && saved.used == used(folder))
                && !is_used(&folder.join(USED))
        })
    }

    fn delete_if(&self, matches: impl Fn(&Path, &Owner) -> bool) -> Result<Vec<Saved>> {
        // Without any, there may be no folder for the lock.
        let folders = self.folders()?;
        if !folders.iter().any(|(folder, owner)| matches(folder, owner)) {
            return Ok(Vec::new());
        }
        let mut deleted = self.delete_builds(&matches)?;
        for (folder, owner) in self.folders()? {
            let found = self.delete_disk(&folder, owner, &matches)?;
            deleted.extend(found.map(|(saved, _)| saved));
        }
        Ok(deleted)
    }

    /// Returns nothing if there is nothing to delete, and otherwise also the disk that was there.
    fn delete_disk(
        &self,
        folder: &Path,
        owner: Owner,
        matches: &impl Fn(&Path, &Owner) -> bool,
    ) -> Result<Option<(Saved, Old)>> {
        let _lock = self.lock()?;
        // Somebody else may have deleted it in the meantime.
        let is_there = Owner::read(folder)?.as_ref() == Some(&owner);
        if !is_there || is_shared(folder) || !matches(folder, &owner) {
            return Ok(None);
        }
        let saved = saved(folder, owner);
        let disk = folder.join(DISK);
        let old = Old::of(&disk);
        // First, so that no session can bring them back, even if this is interrupted. Then what takes space.
        remove_file(&folder.join(GENERATION))?;
        remove_file(&disk)?;
        fs::remove_dir_all(folder)
            .with_context(|| format!("cannot delete {}", folder.display()))?;
        Ok(Some((saved, old)))
    }

    /// Does not hold the lock, because VMs decide how much there is to delete.
    fn delete_builds(&self, matches: &impl Fn(&Path, &Owner) -> bool) -> Result<Vec<Saved>> {
        let mut deleted = Vec::new();
        for (folder, owner) in self.folders()? {
            if !is_shared(&folder) || !matches(&folder, &owner) {
                continue;
            }
            let saved = saved(&folder, owner);
            Builds::new(folder.join(BUILDS)).clear()?;
            // Otherwise, there can be sessions that go on to use the folder.
            if saved.owner.missing().is_some() {
                let _lock = self.lock()?;
                fs::remove_dir(folder.join(BUILDS))
                    .and_then(|()| fs::remove_dir_all(&folder))
                    .with_context(|| format!("cannot delete {}", folder.display()))?;
            }
            deleted.extend(Some(saved).filter(|saved| saved.space.is_some()));
        }
        Ok(deleted)
    }

    /// Whether it is for a worktree that gets a copy, and that has saved nothing else before. Otherwise, its files can be
    /// older than the builds of another one, which a build tool would then take as up to date.
    fn is_new(&self, owner: &Owner) -> bool {
        let Owner::Worktree {
            project,
            folder,
            is_copied: true,
        } = owner
        else {
            return false;
        };
        let others = Owner::Worktree {
            project: project.clone(),
            folder: folder.clone(),
            is_copied: false,
        };
        !self.of(&others).join(DISK).exists()
    }

    /// The disk that was saved last for any worktree of the project, of those that new worktrees get a copy of.
    fn newest_copied(&self, project: Option<&Path>) -> Result<Option<PathBuf>> {
        let disks = self.folders()?.into_iter().filter_map(|(folder, owner)| {
            let is_candidate = matches!(
                owner,
                Owner::Worktree {
                    is_copied: true,
                    ..
                }
            ) && owner.project() == project;
            // Without this, somebody wanted to delete it.
            read_generation(&folder).filter(|_| is_candidate)?;
            let disk = folder.join(DISK);
            let time = disk.metadata().ok()?.modified().ok()?;
            Some((time, disk))
        });
        Ok(disks.max().map(|(_, disk)| disk))
    }

    /// The folders of all owners, also of those for which nothing was saved
    fn folders(&self) -> Result<Vec<(PathBuf, Owner)>> {
        let mut found = Vec::new();
        for entry in entries(&self.folder)? {
            // Behind a link is nothing that hotdesk has stored.
            if !entry.file_type()?.is_dir() {
                continue;
            }
            let folder = entry.path();
            let owner = Owner::read(&folder)?;
            // Others are from another version, or damaged.
            let owner = owner.filter(|owner| folder == self.of(owner));
            found.extend(owner.map(|owner| (folder, owner)));
        }
        Ok(found)
    }

    fn of(&self, owner: &Owner) -> PathBuf {
        self.folder.join(owner.name())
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
        lock(&self.folder.join(LOCK), LOCK_TIMEOUT)
    }
}

/// Creates the folder for this owner. If it belongs to another one or is damaged, it is deleted before. Fails if nobody can
/// say that, because the caches in it may be those of this owner.
fn claim(folder: &Path, owner: &Owner) -> Result<()> {
    if Owner::read(folder)?.as_ref() == Some(owner) {
        return Ok(());
    }
    if folder.symlink_metadata().is_ok() {
        // First what a VM can have made hard to delete
        if is_shared(folder) {
            Builds::new(folder.join(BUILDS)).clear()?;
        }
        fs::remove_dir_all(folder)
            .with_context(|| format!("cannot delete {}", folder.display()))?;
    }
    create_folder(folder)?;
    owner.write(folder)
}

/// Whether sessions use what is in there at the same time, instead of a copy.
fn is_shared(folder: &Path) -> bool {
    folder.join(BUILDS).is_dir()
}

/// Creates what it needs for that. The folder has to exist.
fn use_folder(folder: &Path) -> Result<InUse> {
    let file = folder.join(USED);
    open_lock(&file)?;
    InUse::begin(&file)
}

fn saved(folder: &Path, owner: Owner) -> Saved {
    Saved {
        space: space(folder),
        used: used(folder),
        is_used: is_used(&folder.join(USED)),
        owner,
    }
}

/// When a session has used the folder of an owner for the last time. An earlier hotdesk has only left behind when
/// something was saved.
fn used(folder: &Path) -> SystemTime {
    let times = [USED, DISK, BUILDS].into_iter();
    let times = times.filter_map(|name| folder.join(name).metadata().ok()?.modified().ok());
    times.max().unwrap_or(SystemTime::UNIX_EPOCH)
}

/// How much is saved in the folder of an owner, or nothing if there is nothing.
fn space(folder: &Path) -> Option<u64> {
    if is_shared(folder) {
        return Builds::new(folder.join(BUILDS)).space().ok()?;
    }
    let metadata = folder.join(DISK).metadata().ok()?;
    Some(metadata.blocks() * 512)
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
    use std::{os::unix::fs::symlink, thread};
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
            self.open_for(&Owner::Project(project.into()), name)
        }

        fn open_for(&self, owner: &Owner, name: &str) -> Ticket {
            self.caches
                .open(owner, &self.path(name), Path::new("mke2fs"))
                .unwrap()
        }

        /// Ends a session that has written something to its disk.
        fn save(&self, ticket: &Ticket, name: &str, content: &str) -> bool {
            fs::write(self.path(name), content).unwrap();
            self.caches.save(ticket, &self.path(name)).unwrap()
        }

        /// What the next session finds.
        fn content(&self, project: &str) -> String {
            self.content_for(&Owner::Project(project.into()))
        }

        fn content_for(&self, owner: &Owner) -> String {
            let path = self.path("next");
            self.open_for(owner, "next");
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

        fn owners(&self) -> Vec<Owner> {
            let saved = self.caches.list().unwrap().into_iter();
            let saved = saved.filter(|saved| saved.space.is_some());
            saved.map(|saved| saved.owner).collect()
        }

        fn delete(&self, project: &str) -> Vec<Saved> {
            let project = Some(Path::new(project));
            let deleted = self.caches.delete(|owner| owner.project() == project);
            deleted.unwrap()
        }
    }

    #[test]
    fn the_last_session_wins() {
        let host = host();
        assert_eq!(host.owners(), [] as [Owner; 0]);
        let one = host.open(PROJECT_A, "1");
        hotdesk_disk::finish(&host.path("1")).unwrap();
        assert!(hotdesk_disk::is_clean(&host.path("1")).unwrap());
        let two = host.open(PROJECT_A, "2");
        // Nothing was saved yet.
        assert_eq!(host.owners(), [] as [Owner; 0]);
        assert!(host.save(&two, "2", "two"));
        assert_eq!(host.content(PROJECT_A), "two");
        assert!(host.save(&one, "1", "one"));
        assert!(!host.path("1").exists());
        assert_eq!(host.content(PROJECT_A), "one");

        // Other projects do not see it.
        assert_eq!(host.content("/work/b"), "new");
        assert_eq!(host.owners(), [Owner::Project(PROJECT_A.into())]);
        assert!(host.caches.list().unwrap()[0].space.unwrap() >= 512);
    }

    #[test]
    fn deleted_caches_do_not_come_back() {
        let host = host();
        assert_eq!(host.delete(PROJECT_A), []);
        let first = host.open(PROJECT_A, "1");
        let old = host.open(PROJECT_A, "2");
        assert!(host.save(&first, "1", "one"));
        let deleted = host.delete(PROJECT_A);
        assert_eq!(deleted[0].owner, Owner::Project(PROJECT_A.into()));
        assert!(deleted[0].space.unwrap() > 0);
        assert!(!host.save(&old, "2", "old"));
        assert_eq!(host.content(PROJECT_A), "new");

        // Also not if there are new ones
        let new = host.open(PROJECT_A, "3");
        assert!(host.save(&new, "3", "three"));
        assert!(!host.save(&old, "2", "old"));
        assert_eq!(host.content(PROJECT_A), "three");
        // A session that has not saved anything yet counts as well.
        host.delete(PROJECT_A);
        let running = host.open(PROJECT_A, "4");
        assert_eq!(host.delete(PROJECT_A)[0].space, None);
        assert!(!host.save(&running, "4", "four"));
    }

    #[test]
    fn sessions_go_on_to_use_a_deleted_folder() {
        let host = host();
        let project = host.path("project");
        fs::create_dir(&project).unwrap();
        let owner = Owner::Service {
            project: project.clone(),
            name: "nix".to_owned(),
        };
        let (builds, _in_use) = host.caches.create_builds(&owner).unwrap();
        builds.open().unwrap();
        // Nobody wants to know about an empty one.
        assert_eq!(host.owners(), [] as [Owner; 0]);
        let project = project.to_str().unwrap();
        assert_eq!(host.delete(project), []);
        let file = builds.folder().join(format!("{}.narinfo", "a".repeat(32)));
        fs::write(&file, "x").unwrap();
        assert_eq!(host.owners(), std::slice::from_ref(&owner));
        assert_eq!(host.delete(project)[0].owner, owner);
        fs::write(&file, "x").unwrap();
        assert_eq!(host.owners(), std::slice::from_ref(&owner));

        fs::remove_dir(project).unwrap();
        assert_eq!(host.delete(project).len(), 1);
        assert_eq!(host.caches.list().unwrap(), []);
    }

    #[test]
    fn an_interrupted_deletion_brings_nothing_back() {
        let host = host();
        let old = host.open(PROJECT_A, "1");
        assert!(host.save(&old, "1", "one"));
        // After the first step
        fs::remove_file(old.folder.join(GENERATION)).unwrap();
        assert!(!host.save(&old, "2", "two"));
        assert_eq!(host.owners(), [Owner::Project(PROJECT_A.into())]);
        // The next session does not use what is left, and deleting it again works too.
        assert_eq!(host.content(PROJECT_A), "new");
        assert_eq!(host.owners(), [] as [Owner; 0]);
        assert!(!host.save(&old, "2", "two"));
        fs::remove_file(old.folder.join(GENERATION)).unwrap();
        assert_eq!(host.delete(PROJECT_A).len(), 1);
        assert!(!old.folder.exists());
    }

    #[test]
    fn caches_that_do_not_match_are_not_used() {
        let host = host();
        let owner = Owner::Project(PROJECT_A.into());
        for (disk, stored) in [("1", "/work/b"), ("2", "")] {
            let old = host.open(PROJECT_A, disk);
            assert!(host.save(&old, disk, "one"));
            fs::write(old.folder.join("project"), stored).unwrap();
            assert_eq!(host.owners(), [] as [Owner; 0]);
            assert_eq!(host.delete("/work/b"), []);
            assert_eq!(host.content(PROJECT_A), "new");
            assert!(!host.save(&old, "late", "two"));

            let (builds, _in_use) = host.caches.create_builds(&owner).unwrap();
            builds.open().unwrap();
            fs::write(builds.folder().join("a"), "a").unwrap();
            fs::write(old.folder.join("project"), stored).unwrap();
            host.caches.create_builds(&owner).unwrap();
            assert!(!builds.folder().exists());
        }
        // From before there were versions
        let old = host.caches.folder.join("0123456789abcdef".repeat(4));
        fs::create_dir(&old).unwrap();
        owner.write(&old).unwrap();
        fs::write(old.join(DISK), "old").unwrap();
        host.delete(PROJECT_A);
        assert_eq!(host.caches.list().unwrap(), []);
        assert_eq!(host.content(PROJECT_A), "new");
        assert!(old.join(DISK).exists());
    }

    #[test]
    fn caches_survive_an_owner_that_cannot_be_read() {
        let host = host();
        let ticket = host.open(PROJECT_A, "1");
        assert!(host.save(&ticket, "1", "one"));
        let owner = Owner::Project(PROJECT_A.into());
        // Reading it fails for every user, also for root.
        let file = ticket.folder.join("project");
        fs::remove_file(&file).unwrap();
        symlink("project", &file).unwrap();
        let result = host
            .caches
            .open(&owner, &host.path("2"), Path::new("mke2fs"));
        let error = format!("{:#}", result.unwrap_err());
        assert!(error.contains("cannot read"), "{error}");
        assert!(host.caches.create_builds(&owner).is_err());
        assert!(host.caches.list().is_err());
        fs::remove_file(&file).unwrap();
        owner.write(&ticket.folder).unwrap();
        assert_eq!(host.content(PROJECT_A), "one");
    }

    #[test]
    fn nobody_waits_until_the_space_of_an_old_disk_is_free() {
        let host = host();
        let ticket = host.open(PROJECT_A, "1");
        assert!(host.save(&ticket, "1", "one"));
        let is_kept = |old: &Old| {
            // Another session can start by now.
            drop(host.caches.lock().unwrap());
            old.0.as_ref().unwrap().metadata().unwrap().nlink() == 0
        };

        fs::write(host.path("2"), "two").unwrap();
        let old = host.caches.replace(&ticket, &host.path("2")).unwrap();
        assert!(is_kept(&old.unwrap()));

        let owner = Owner::Project(PROJECT_A.into());
        let deleted = host
            .caches
            .delete_disk(&ticket.folder, owner, &|_, _| true)
            .unwrap();
        assert!(is_kept(&deleted.unwrap().1));
        assert!(!ticket.folder.exists());
    }

    #[test]
    fn two_can_delete_at_once() {
        let host = host();
        host.open(PROJECT_A, "1");
        let lock = host.caches.lock().unwrap();
        let folder = host.caches.of(&Owner::Project(PROJECT_A.into()));
        thread::scope(|scope| {
            let second = scope.spawn(|| host.delete(PROJECT_A));
            // It waits by now, and the first one is done.
            thread::sleep(Duration::from_millis(50));
            fs::remove_dir_all(folder).unwrap();
            drop(lock);
            assert_eq!(second.join().unwrap(), []);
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
                        host.delete(PROJECT_A);
                    }
                });
            }
        });
        assert_eq!(host.owners(), [] as [Owner; 0]);
    }

    #[test]
    fn unused_caches_can_be_deleted() {
        let host = host();
        let nix = Owner::Service {
            project: PROJECT_A.into(),
            name: "nix".to_owned(),
        };
        let ticket = host.open(PROJECT_A, "1");
        assert!(host.save(&ticket, "1", "one"));
        let (builds, in_use) = host.caches.create_builds(&nix).unwrap();
        builds.open().unwrap();
        fs::write(builds.folder().join("a"), "a").unwrap();

        // Nothing goes away under a session.
        let listed = host.caches.list().unwrap();
        assert!(listed.iter().all(|saved| saved.is_used));
        assert_eq!(host.caches.delete_unused(&listed).unwrap(), []);
        drop((ticket, in_use));

        // Somebody has used it in the meantime.
        let listed = eventually(|| {
            let listed = host.caches.list().unwrap();
            let is_unused = listed.iter().all(|saved| !saved.is_used);
            is_unused.then_some(listed)
        });
        assert_eq!(host.content(PROJECT_A), "one");
        let left = |listed: &[Saved]| {
            host.caches.delete_unused(listed).unwrap();
            host.owners()
        };
        let changed = [Owner::Project(PROJECT_A.into())];
        eventually(|| (left(&listed) == changed).then_some(()));
        eventually(|| left(&host.caches.list().unwrap()).is_empty().then_some(()));
    }

    /// Other tests start programs, which inherit every lock for a moment.
    fn eventually<T>(find: impl Fn() -> Option<T>) -> T {
        for _ in 0..500 {
            if let Some(found) = find() {
                return found;
            }
            thread::sleep(Duration::from_millis(10));
        }
        panic!("something still has a lock");
    }

    #[test]
    fn the_last_use_is_known() {
        let host = host();
        let day = Duration::from_hours(24);
        let used = || host.caches.list().unwrap()[0].used.elapsed().unwrap();
        let ticket = host.open(PROJECT_A, "1");
        let folder = ticket.folder.clone();
        assert!(host.save(&ticket, "1", "one"));
        drop(ticket);
        for name in [USED, DISK] {
            let file = File::open(folder.join(name)).unwrap();
            file.set_modified(SystemTime::now() - 9 * day).unwrap();
        }
        assert!(used() > 8 * day);
        // A session that changes nothing counts as well.
        host.content(PROJECT_A);
        assert!(used() < day);
        // From before this was written down
        fs::remove_file(folder.join(USED)).unwrap();
        assert!(used() > 8 * day);
    }

    fn worktree(folder: &str) -> Owner {
        Owner::Worktree {
            project: PROJECT_A.into(),
            folder: folder.into(),
            is_copied: false,
        }
    }

    fn copied(folder: &str) -> Owner {
        Owner::Worktree {
            project: PROJECT_A.into(),
            folder: folder.into(),
            is_copied: true,
        }
    }

    #[test]
    fn each_owner_has_its_own_disk() {
        let host = host();
        let shared = [":global", "work"].map(|key| Owner::Key(key.into()));
        let owners = [
            &shared[..],
            &[
                Owner::Project(PROJECT_A.into()),
                worktree("/tree"),
                copied("/tree"),
                worktree(PROJECT_A),
                Owner::Project("/work/b".into()),
            ],
        ]
        .concat();
        for (number, owner) in owners.iter().enumerate().rev() {
            let name = number.to_string();
            let ticket = host.open_for(owner, &name);
            assert!(host.save(&ticket, &name, &format!("{owner:?}")));
        }
        assert_eq!(host.owners(), owners);
        for owner in &owners {
            assert_eq!(host.content_for(owner), format!("{owner:?}"));
        }
        // Those that other projects can use are left alone.
        assert_eq!(host.delete(PROJECT_A).len(), 4);
        assert_eq!(host.owners(), [&owners[..2], &owners[6..]].concat());
        let is_global = |owner: &Owner| *owner == shared[0];
        assert_eq!(host.caches.delete(is_global).unwrap().len(), 1);
        assert_eq!(host.owners(), [&owners[1..2], &owners[6..]].concat());
    }

    #[test]
    fn a_new_worktree_starts_empty() {
        let host = host();
        for (name, owner) in [
            ("1", Owner::Project(PROJECT_A.into())),
            ("2", worktree("/a")),
        ] {
            let ticket = host.open_for(&owner, name);
            assert!(host.save(&ticket, name, name));
        }
        assert_eq!(host.content_for(&worktree("/new")), "new");
        assert_eq!(host.content_for(&worktree("/a")), "2");
        // Nothing was saved for the new one so far.
        assert_eq!(host.owners().len(), 2);
        let worktrees = host.caches.worktrees(Path::new(PROJECT_A)).unwrap();
        assert_eq!(worktrees.len(), 2);
    }

    #[test]
    fn a_new_worktree_can_start_with_a_copy_of_what_was_saved_last() {
        let host = host();
        let (a, b) = (
            host.open_for(&copied("/a"), "a"),
            host.open_for(&copied("/b"), "b"),
        );
        // The order of the ends counts, and not when something was written.
        fs::write(host.path("a"), "a").unwrap();
        assert!(host.save(&b, "b", "b"));
        assert!(host.caches.save(&a, &host.path("a")).unwrap());
        assert_eq!(host.content_for(&copied("/new")), "a");
        assert_eq!(host.content_for(&copied("/b")), "b");
        // Nothing was saved for the new one so far.
        assert_eq!(host.owners().len(), 2);
        // The deletion of the newest one was interrupted.
        fs::remove_file(a.folder.join(GENERATION)).unwrap();
        assert_eq!(host.content_for(&copied("/new")), "b");
        fs::write(a.folder.join(GENERATION), &a.generation).unwrap();
        // Not for another repository
        let other = Owner::Worktree {
            project: "/work/b".into(),
            folder: "/c".into(),
            is_copied: true,
        };
        assert_eq!(host.content_for(&other), "new");
        // It is its own copy from now on.
        let new = host.open_for(&copied("/new"), "new");
        assert!(host.save(&new, "new", "changed"));
        assert_eq!(host.content_for(&copied("/a")), "a");

        // Other caches of a worktree never get into a copy, and start empty.
        let others = host.open_for(&worktree("/a"), "others");
        assert!(host.save(&others, "others", "others"));
        assert_eq!(host.content_for(&copied("/other")), "changed");
        assert_eq!(host.content_for(&worktree("/other")), "new");
    }

    #[test]
    fn a_worktree_that_has_saved_caches_gets_no_copy() {
        let host = host();
        for (name, owner) in [("a", copied("/a")), ("old", worktree("/old"))] {
            let ticket = host.open_for(&owner, name);
            assert!(host.save(&ticket, name, name));
        }
        assert_eq!(host.content_for(&copied("/old")), "new");
        assert_eq!(host.content_for(&copied("/new")), "a");
    }
}

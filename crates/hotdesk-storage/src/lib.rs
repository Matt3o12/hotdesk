//! Everything on the host that can be created again, as one list, and what of it can go.
//!
//! Where and how it is stored is up to the crates that store it. This one only brings together what they know, chooses, and
//! asks them to delete it. The states of agents are missing here on purpose, because nothing can create those again.

use std::{
    path::PathBuf,
    time::{Duration, SystemTime},
};

use anyhow::Result;
use hotdesk_cache::{Caches, Saved};
use hotdesk_disk::{Stored, Template};
use hotdesk_extensions::{docker, nix};
use hotdesk_prepared::{Entry, Store};
use hotdesk_stored::{Missing, Owner};

/// Where all of it is
pub struct Storage<'a> {
    pub shells: Store,
    pub caches: Caches,
    pub images: Template<'a>,
    /// The folder of [`hotdesk_system`]
    pub systems: PathBuf,
    /// The folder with all agents
    pub agents: PathBuf,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Kind {
    DevShells,
    Caches,
    Docker,
    NixBuilds,
}

/// A small file, whatever is in it
const COMMIT_SPACE: u64 = 4096;

/// Something that belongs to a project, a profile or a key. A project can have several of one kind.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Item {
    pub owner: Owner,
    pub kind: Kind,
    /// What it takes on the host at most, in bytes. Files can share some of it.
    pub space: u64,
    /// When it was used for the last time
    pub used: SystemTime,
    /// Whether a session uses it
    pub is_used: bool,
    source: Source,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Source {
    Shell(Entry),
    /// The commit that is left of the dev shells from an address. It only goes if the user deletes it.
    Commit,
    Cache(Saved),
}

/// Why nobody probably needs something any more
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum Reason {
    /// The project does not exist any more.
    Project,
    /// The same for this worktree
    Worktree(PathBuf),
    /// For this time
    Unused(Duration),
}

/// What nobody probably needs any more. Only [`Storage::stale`] decides what that is, and nobody can add anything to it.
#[derive(Debug)]
pub struct Stale {
    items: Vec<(Item, Reason)>,
    shared: Shared,
}

/// What belongs to nobody in particular
#[derive(Debug, Default)]
pub struct Shared {
    images: Vec<Stored>,
    systems: Vec<(Owner, Vec<Entry>)>,
    agents: Vec<(Owner, Vec<Entry>)>,
}

/// What came of a deletion
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Deleted {
    /// What was really deleted took this much at most, in bytes.
    pub space: u64,
    /// Whose dev shells were left alone, because one is being prepared
    pub busy: Vec<Owner>,
}

impl Item {
    /// Whether anything can be gained by deleting it
    pub fn matters(&self) -> bool {
        self.space > 0 || self.is_used
    }

    /// Why it can go, if it can. `limit` is for how long everything stays without being used.
    fn reason(&self, limit: Duration) -> Option<Reason> {
        if self.is_used || self.source == Source::Commit {
            return None;
        }
        match self.owner.missing() {
            Some(Missing::Project) => Some(Reason::Project),
            Some(Missing::Worktree(folder)) => Some(Reason::Worktree(folder.to_owned())),
            None => {
                let unused = self.used.elapsed().unwrap_or_default();
                (unused >= limit).then_some(Reason::Unused(unused))
            }
        }
    }
}

impl Stale {
    pub fn items(&self) -> &[(Item, Reason)] {
        &self.items
    }

    pub fn shared(&self) -> &Shared {
        &self.shared
    }

    /// What it takes at most, in bytes
    pub fn space(&self) -> u64 {
        let items = self.items.iter().map(|(item, _)| item.space);
        items.sum::<u64>() + self.shared.image_space() + self.shared.agent_space()
    }
}

impl Shared {
    pub fn image_space(&self) -> u64 {
        let images = self.images.iter().map(|image| image.space);
        images.sum::<u64>() + hotdesk_prepared::space(&self.systems)
    }

    pub fn agent_space(&self) -> u64 {
        hotdesk_prepared::space(&self.agents)
    }
}

impl Deleted {
    /// `space` is missing if one of them is being prepared.
    fn add_shells(&mut self, owner: &Owner, space: Option<u64>) {
        match space {
            Some(space) => self.space += space,
            None => self.busy.push(owner.clone()),
        }
    }
}

impl Storage<'_> {
    /// Everything that belongs to somebody. Also what a session could have saved but has not, see [`Item::matters`].
    pub fn list(&self) -> Result<Vec<Item>> {
        let mut items = Vec::new();
        for (owner, entries) in hotdesk_prepared::all(&self.shells)? {
            if entries.is_empty()
                && let Some(used) = hotdesk_prepared::origin_time(&self.shells, &owner)
            {
                items.push(Item {
                    owner: owner.clone(),
                    kind: Kind::DevShells,
                    space: COMMIT_SPACE,
                    used,
                    is_used: false,
                    source: Source::Commit,
                });
            }
            items.extend(entries.into_iter().map(|entry| Item {
                owner: owner.clone(),
                kind: Kind::DevShells,
                space: entry.space(),
                used: entry.used(),
                is_used: entry.is_held(),
                source: Source::Shell(entry),
            }));
        }
        items.extend(self.caches.list()?.into_iter().map(|saved| Item {
            owner: saved.owner.clone(),
            kind: kind(&saved.owner),
            space: saved.space.unwrap_or_default(),
            used: saved.used,
            is_used: saved.is_used,
            source: Source::Cache(saved),
        }));
        Ok(items)
    }

    /// What all system images take, and all agents
    pub fn shared_space(&self) -> Result<(u64, u64)> {
        let images = self.images.stored()?;
        let images = images.iter().map(|image| image.space).sum::<u64>();
        let systems = hotdesk_system::space(&self.systems)?;
        Ok((images + systems, hotdesk_agents::space(&self.agents)?))
    }

    /// What of these items can go, and of the system images and agents if `has_shared` is true. `limit` is for how long
    /// everything stays without being used.
    pub fn stale(&self, items: Vec<Item>, limit: Duration, has_shared: bool) -> Result<Stale> {
        let items = items.into_iter().filter(Item::matters);
        let items = items.filter_map(|item| {
            let reason = item.reason(limit)?;
            Some((item, reason))
        });
        Ok(Stale {
            items: items.collect(),
            shared: if has_shared {
                self.unused_shared(limit)?
            } else {
                Shared::default()
            },
        })
    }

    /// System images and agents that nobody has used for this time. Never the image of this hotdesk, the updated
    /// system for the next session, nor the newest version of an agent.
    fn unused_shared(&self, limit: Duration) -> Result<Shared> {
        let is_unused = |image: &Stored| {
            let unused = image.used.elapsed().unwrap_or_default();
            !image.is_current && unused >= limit
        };
        let mut images = self.images.stored()?;
        images.retain(is_unused);
        Ok(Shared {
            images,
            systems: hotdesk_system::unused(&self.systems, limit)?,
            agents: hotdesk_agents::unused(&self.agents, limit)?,
        })
    }

    /// Deletes everything of these kinds that belongs to the owners of the items, also if a session uses it. Sessions keep
    /// their copies.
    pub fn delete(&self, items: &[Item]) -> Result<Deleted> {
        let mut deleted = Deleted::default();
        for owner in owners(items.iter(), Kind::DevShells) {
            deleted.add_shells(owner, hotdesk_prepared::forget(&self.shells, owner)?);
        }
        let is_cached = |owner: &Owner| {
            let mut items = items.iter();
            items.any(|item| item.owner == *owner && item.kind != Kind::DevShells)
        };
        deleted.space += space(&self.caches.delete(is_cached)?);
        Ok(deleted)
    }

    /// Deletes all of it, except for what somebody uses now, or has used since it was listed.
    pub fn delete_stale(&self, Stale { items, shared }: &Stale) -> Result<Deleted> {
        let mut deleted = Deleted::default();
        let items = || items.iter().map(|(item, _)| item);
        for owner in owners(items(), Kind::DevShells) {
            let is_wanted = |entry: &Entry| {
                let mut items = items();
                items.any(|item| matches!(&item.source, Source::Shell(listed) if listed == entry))
                    && !entry.is_held()
            };
            let space = hotdesk_prepared::delete(&self.shells, owner, &is_wanted)?;
            deleted.add_shells(owner, space);
        }
        let saved = items().filter_map(|item| match &item.source {
            Source::Cache(saved) => Some(saved.clone()),
            Source::Shell(_) | Source::Commit => None,
        });
        deleted.space += space(&self.caches.delete_unused(&saved.collect::<Vec<_>>())?);
        deleted.space += self.images.delete(&shared.images)?;
        deleted.space += hotdesk_system::delete(&self.systems, &shared.systems)?;
        deleted.space += hotdesk_agents::delete(&self.agents, &shared.agents)?;
        Ok(deleted)
    }
}

fn kind(owner: &Owner) -> Kind {
    match owner {
        Owner::Service { name, .. } if name == docker::NAME => Kind::Docker,
        Owner::Service { name, .. } if name == nix::NAME => Kind::NixBuilds,
        _ => Kind::Caches,
    }
}

/// The owners of all items of this kind, each one once
fn owners<'a>(items: impl Iterator<Item = &'a Item>, kind: Kind) -> Vec<&'a Owner> {
    let items = items.filter(|item| item.kind == kind);
    let mut owners: Vec<_> = items.map(|item| &item.owner).collect();
    owners.sort();
    owners.dedup();
    owners
}

fn space(caches: &[Saved]) -> u64 {
    caches.iter().filter_map(|saved| saved.space).sum()
}

#[cfg(test)]
mod tests {
    use super::*;
    use hotdesk_prepared::Prepared;
    use std::{
        fs::{self, File},
        os::unix::fs::symlink,
        path::Path,
        sync::{Mutex, MutexGuard, PoisonError},
    };
    use tempfile::TempDir;

    const DAY: Duration = Duration::from_hours(24);
    const LIMIT: Duration = Duration::from_hours(90 * 24);

    /// Only one test at a time has a host. Creating a disk starts a program, which inherits every lock of this process
    /// for a moment. What another test has just released would still be in use.
    struct Host(
        TempDir,
        #[expect(dead_code, reason = "the turn ends with it")] MutexGuard<'static, ()>,
    );

    static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());

    impl Host {
        fn new() -> Self {
            // The failure of one test says nothing about the others.
            let turn = ONE_AT_A_TIME.lock().unwrap_or_else(PoisonError::into_inner);
            let host = Self(tempfile::tempdir().unwrap(), turn);
            fs::create_dir(host.path("project")).unwrap();
            host
        }

        fn path(&self, name: &str) -> PathBuf {
            self.0.path().join(name)
        }

        fn storage(&self) -> Storage<'_> {
            Storage {
                shells: Store {
                    folder: self.path("cache/shells"),
                    version: 1,
                    info: "info",
                    disk: "disk",
                    origin: "origin",
                },
                caches: Caches::new(self.path("cache/caches")),
                images: Template {
                    folder: self.path("cache/images"),
                    image: self.path("image"),
                    size: 1 << 20,
                    resize2fs: Path::new("/missing/resize2fs"),
                },
                systems: self.path("cache"),
                agents: self.path("cache/agents"),
            }
        }

        fn shell(&self, project: &Path, days: u32) -> Entry {
            let prepared =
                Prepared::open(&self.storage().shells, &Owner::Project(project.to_owned()))
                    .unwrap();
            let lock = prepared.lock(&|| {}, &|| false).unwrap();
            let entry = lock.save(None, b"info").unwrap();
            entry.set_used(SystemTime::now() - DAY * days).unwrap();
            entry
        }

        fn cache(&self, owner: &Owner, days: u32) {
            let caches = self.storage().caches;
            let disk = self.path("disk");
            drop(caches.open(owner, &disk, Path::new("mke2fs")).unwrap());
            fs::write(&disk, "content").unwrap();
            let ticket = caches.open(owner, &self.path("other"), Path::new("mke2fs"));
            assert!(caches.save(&ticket.unwrap(), &disk).unwrap());
            // Without clones, a disk needs a second file.
            for name in ["other", "other.base", "disk.base"] {
                let _ = fs::remove_file(self.path(name));
            }
            let folder = self.path("cache/caches").join(owner.name());
            for name in ["used", "copy.img"] {
                let file = File::open(folder.join(name)).unwrap();
                file.set_modified(SystemTime::now() - DAY * days).unwrap();
            }
        }

        /// What can go of what belongs to somebody
        fn stale(&self, limit: Duration) -> Stale {
            let storage = self.storage();
            storage
                .stale(storage.list().unwrap(), limit, false)
                .unwrap()
        }

        fn left(&self) -> Vec<(Kind, Owner)> {
            let items = self.storage().list().unwrap().into_iter();
            items.map(|item| (item.kind, item.owner)).collect()
        }
    }

    fn service(project: &Path, name: &str) -> Owner {
        Owner::Service {
            project: project.to_owned(),
            name: name.to_owned(),
        }
    }

    #[test]
    fn kinds_come_from_whoever_has_stored_it() {
        let host = Host::new();
        let project = host.path("project");
        host.shell(&project, 0);
        host.cache(&Owner::Key("work".to_owned()), 0);
        host.cache(&service(&project, docker::NAME), 0);
        host.cache(&service(&project, nix::NAME), 0);
        let items = host.storage().list().unwrap();
        assert!(items.iter().all(Item::matters));
        let mut kinds: Vec<_> = items.iter().map(|item| item.kind).collect();
        kinds.sort();
        assert_eq!(
            kinds,
            [Kind::DevShells, Kind::Caches, Kind::Docker, Kind::NixBuilds]
        );
    }

    #[test]
    fn what_is_missing_or_unused_can_go() {
        let host = Host::new();
        let (project, gone) = (host.path("project"), host.path("gone"));
        let of = |project: &Path| Owner::Project(project.to_owned());
        let worktree = Owner::Worktree {
            project: project.clone(),
            folder: gone.clone(),
            is_copied: false,
        };
        host.shell(&project, 89);
        host.shell(&project, 91);
        host.shell(&gone, 0);
        host.cache(&of(&project), 0);
        host.cache(&worktree, 0);
        host.cache(&Owner::Key("work".to_owned()), 100);
        let stale = host.stale(LIMIT);
        let reasons: Vec<_> = stale
            .items
            .iter()
            .map(|(item, reason)| match reason {
                Reason::Unused(time) => (item.kind, Reason::Unused(DAY * days(*time))),
                reason => (item.kind, reason.clone()),
            })
            .collect();
        for expected in [
            (Kind::DevShells, Reason::Unused(DAY * 91)),
            (Kind::DevShells, Reason::Project),
            (Kind::Caches, Reason::Worktree(gone.clone())),
            (Kind::Caches, Reason::Unused(DAY * 100)),
        ] {
            assert!(reasons.contains(&expected), "{reasons:?}");
        }
        assert_eq!(reasons.len(), 4);

        let deleted = host.storage().delete_stale(&stale);
        assert!(deleted.unwrap().space > 0);
        let left = [
            (Kind::DevShells, of(&project)),
            (Kind::Caches, of(&project)),
        ];
        assert_eq!(host.left(), left);
        assert_eq!(host.stale(LIMIT).items, []);
        assert_eq!(host.stale(DAY).items.len(), 1);
    }

    #[test]
    fn updated_systems_count_as_images() {
        let host = Host::new();
        let image = host.path("image");
        fs::create_dir(&image).unwrap();
        let systems = hotdesk_system::Systems::new(&host.path("cache"), &image).unwrap();
        let opened = systems.open().unwrap();
        let updating = opened.lock(&|| {}, &|| false).unwrap();
        for _ in 0..2 {
            let disk = updating.work().unwrap().join("disk");
            fs::write(&disk, "system").unwrap();
            assert!(updating.save(&disk, vec![], vec![]).unwrap());
        }
        drop(updating);
        let storage = host.storage();
        let (all, _) = storage.shared_space().unwrap();
        let unused = storage.stale(vec![], Duration::ZERO, true).unwrap();
        let space = unused.space();
        assert!(space > 0 && space < all);
        let deleted = storage.delete_stale(&unused).unwrap();
        assert_eq!(deleted.space, space);
        assert!(systems.current().unwrap().is_some());
        assert_eq!(storage.shared_space().unwrap().0, all - space);
    }

    fn days(time: Duration) -> u32 {
        u32::try_from(time.as_secs() / DAY.as_secs()).unwrap()
    }

    #[test]
    fn what_is_in_use_stays() {
        let host = Host::new();
        let gone = host.path("gone");
        let owner = Owner::Project(gone.clone());
        let shell = host.shell(&gone, 100);
        host.cache(&owner, 100);
        let stale = host.stale(LIMIT);
        assert_eq!(stale.items.len(), 2);

        // Both start while the user reads the question.
        let used = shell.hold().unwrap();
        let caches = host.storage().caches;
        let ticket = caches.open(&owner, &host.path("disk"), Path::new("mke2fs"));
        assert_eq!(host.stale(DAY).items, []);
        let storage = host.storage();
        let deleted = storage.delete_stale(&stale);
        assert_eq!(deleted.unwrap(), Deleted::default());
        assert_eq!(host.left().len(), 2);
        // Also afterwards, because it is not the same any more.
        drop((used, ticket));
        storage.delete_stale(&stale).unwrap();
        assert_eq!(host.left().len(), 2);

        // Whoever names it wants to delete it anyway.
        let _used = shell.hold().unwrap();
        storage.delete(&storage.list().unwrap()).unwrap();
        assert_eq!(host.left(), []);
    }

    #[test]
    fn a_shell_that_is_being_prepared_is_left_alone() {
        let host = Host::new();
        let project = host.path("project");
        host.shell(&project, 100);
        host.cache(&Owner::Project(project.clone()), 100);
        let storage = host.storage();
        let prepared = Prepared::open(&storage.shells, &Owner::Project(project.clone())).unwrap();
        let _lock = prepared.lock(&|| {}, &|| false).unwrap();
        let deleted = storage.delete(&storage.list().unwrap()).unwrap();
        let owner = Owner::Project(project);
        assert_eq!(deleted.busy, std::slice::from_ref(&owner));
        assert_eq!(host.left(), [(Kind::DevShells, owner)]);
    }

    #[test]
    fn only_chosen_kinds_are_deleted() {
        let host = Host::new();
        let project = host.path("project");
        host.shell(&project, 0);
        host.cache(&Owner::Project(project.clone()), 0);
        host.cache(&service(&project, docker::NAME), 0);
        let storage = host.storage();
        let mut items = storage.list().unwrap();
        items.retain(|item| item.kind == Kind::Caches);
        storage.delete(&items).unwrap();
        let left: Vec<_> = host.left().into_iter().map(|(kind, _)| kind).collect();
        assert_eq!(left, [Kind::DevShells, Kind::Docker]);
    }

    #[test]
    fn nothing_behind_a_link_is_deleted() {
        let host = Host::new();
        let owner = Owner::Project(host.path("gone"));
        host.cache(&owner, 100);
        host.shell(&host.path("gone"), 100);
        for kind in ["cache/caches", "cache/shells"] {
            let folder = host.path(kind).join(owner.name());
            let elsewhere = host.path(&kind.replace("cache/", "my-"));
            fs::rename(&folder, &elsewhere).unwrap();
            symlink(&elsewhere, &folder).unwrap();
        }
        let storage = host.storage();
        assert_eq!(storage.list().unwrap(), []);
        assert!(host.path("my-caches/copy.img").exists());
    }

    #[test]
    fn the_image_of_this_version_stays() {
        let host = Host::new();
        fs::write(host.path("image"), "").unwrap();
        fs::create_dir_all(host.path("cache/images")).unwrap();
        let file = File::create(host.path("cache/images/old.img")).unwrap();
        file.set_modified(SystemTime::now() - DAY * 8).unwrap();
        let storage = host.storage();
        let stale = |limit| storage.stale(vec![], limit, true).unwrap();
        assert_eq!(stale(DAY * 9).shared.images.len(), 0);
        let old = stale(DAY * 7);
        assert_eq!(old.shared.images.len(), 1);
        storage.delete_stale(&old).unwrap();
        assert!(!host.path("cache/images/old.img").exists());

        // Without the image, nobody knows which one it is.
        fs::remove_file(host.path("image")).unwrap();
        File::create(host.path("cache/images/old.img")).unwrap();
        assert_eq!(stale(Duration::ZERO).shared.images.len(), 0);
    }

    #[test]
    fn only_the_user_deletes_the_commit_of_an_address() {
        let host = Host::new();
        let storage = host.storage();
        let owner = Owner::Address("github:a/b".to_owned());
        let prepared = Prepared::open(&storage.shells, &owner).unwrap();
        let lock = prepared.lock(&|| {}, &|| false).unwrap();
        lock.set_origin(b"commit").unwrap();
        let entry = lock.save(None, b"info").unwrap();
        entry.set_used(SystemTime::now() - DAY * 100).unwrap();
        drop(lock);

        let stale = host.stale(LIMIT);
        assert_eq!(stale.items.len(), 1);
        storage.delete_stale(&stale).unwrap();
        assert_eq!(host.stale(Duration::ZERO).items, []);
        assert_eq!(host.left(), [(Kind::DevShells, owner)]);
        assert_eq!(prepared.origin().unwrap().unwrap(), b"commit");

        storage.delete(&storage.list().unwrap()).unwrap();
        assert_eq!(host.left(), []);
        assert_eq!(prepared.origin().unwrap(), None);
    }
}

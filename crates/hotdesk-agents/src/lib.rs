//! Keeps installed agents on the host, and shows them to VMs.
//!
//! Each version is a disk of its own, which is written once and before any VM gets it. A session only gets a clone, so
//! it can neither change what later ones start with nor be disturbed if a version is deleted.
//!
//! This does not know where an agent comes from or what is on its disk.

mod memory;

use std::{
    cell::Cell,
    path::{Path, PathBuf},
    time::{Duration, SystemTime},
};

use anyhow::{Context, Result};
use hotdesk_disk_mount::READ_ONLY;
use hotdesk_prepared::{Entry, Prepared, Store};
use hotdesk_rules::{Rule, line};
use hotdesk_stored::Owner;

pub use memory::{Checked, Memory};

/// How the VM recognises the disk. The platform has to pass this on as its serial number.
pub const SERIAL: &str = "hotdesk-agent";

/// Where the disk is in the VM
pub const FOLDER: &str = "/opt/hotdesk/agent";

/// A version is deleted when nobody used it for this long, see [`clean`] for exceptions. Whoever has chosen some versions
/// needs all of them, however many there are.
const UNUSED: Duration = Duration::from_hours(30 * 24);

/// Whenever a session uses a version from a channel, it counts as if nobody had used it for this long. Once the channel
/// names another one, it only stays for a day after that, which is enough for a session that is just starting with it. The
/// same time covers the moment before the channel names it.
const ALREADY_UNUSED: Duration = Duration::from_hours(29 * 24);

/// How long to wait before a file that is not complete counts as forgotten
const FORGOTTEN: Duration = Duration::from_hours(1);

/// Change this when disks are written differently.
const FORMAT: u32 = 1;

/// How the caller waits for its turn, and for the work after that
pub struct Turn<'a> {
    /// Called if another hotdesk installs something from the same source at the moment
    pub waiting: &'a dyn Fn(),
    /// Work ends with an error soon after this returns true.
    pub stopped: &'a dyn Fn() -> bool,
}

/// Why somebody needs a version, which decides how long it stays
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reason {
    /// The user has chosen exactly this one.
    Chosen,
    /// It is the newest one of a channel, see [`Memory`]. There are many of them, and nobody goes back to an old one.
    Newest,
}

/// The installed agents that come from one source. Different sources never wait for each other.
#[derive(Debug)]
pub struct Installed(Prepared);

impl Installed {
    /// `all` is the folder for the agents of all sources.
    pub fn open(all: &Path, source: &str) -> Result<Self> {
        Prepared::open(&store(all), &Owner::Project(source.into())).map(Self)
    }

    /// Whether no other hotdesk installs something from this source. If one does, it is an update most of the time.
    pub fn is_idle(&self) -> Result<bool> {
        let is_busy = Cell::new(false);
        match self.0.lock(&|| is_busy.set(true), &|| is_busy.get()) {
            Err(_) if is_busy.get() => Ok(false),
            lock => lock.map(|_| true),
        }
    }

    /// The disk with exactly this agent, if it is installed. `id` has to stand for everything that decides about the
    /// content.
    pub fn find(&self, id: &str, reason: Reason) -> Result<Option<PathBuf>> {
        let entries = self.0.entries()?.into_iter();
        let mut fitting = entries.filter(|entry| entry.info == info(id));
        let now = SystemTime::now();
        // One that was just deleted by somebody else does not count.
        let is_there = |entry: &Entry| {
            let used = match reason {
                Reason::Chosen => now,
                // Somebody may have chosen the same version.
                Reason::Newest => entry.used().max(now - ALREADY_UNUSED),
            };
            entry.disk().is_some() && entry.set_used(used).is_ok()
        };
        Ok(fitting.find(is_there).and_then(|entry| entry.disk()))
    }

    /// Whether this agent is installed. Changes nothing, not even how long it stays.
    pub fn has(all: &Path, source: &str, id: &str) -> Result<bool> {
        let Some(installed) = Prepared::existing(&store(all), &Owner::Project(source.into()))
        else {
            return Ok(false);
        };
        let mut entries = installed.entries()?.into_iter();
        Ok(entries.any(|entry| entry.info == info(id) && entry.disk().is_some()))
    }

    /// The same, but calls `create` with the place for the disk if it is not installed. If two need the same at
    /// once, only one of them does the work.
    pub fn find_or_create(
        &self,
        id: &str,
        reason: Reason,
        turn: &Turn,
        create: impl FnOnce(&Path) -> Result<()>,
    ) -> Result<PathBuf> {
        if let Some(disk) = self.find(id, reason)? {
            return Ok(disk);
        }
        let lock = self.0.lock(turn.waiting, turn.stopped)?;
        if let Some(disk) = self.find(id, reason)? {
            return Ok(disk);
        }
        let disk = lock.work()?.join("disk");
        create(&disk)?;
        let entry = lock.save(Some(&disk), &info(id))?;
        if reason == Reason::Newest {
            entry.set_used(SystemTime::now() - ALREADY_UNUSED)?;
        }
        entry
            .disk()
            .context("the installed agent was deleted. Please try again")
    }
}

fn info(id: &str) -> Vec<u8> {
    format!("{FORMAT} {id}").into()
}

fn store(all: &Path) -> Store {
    Store {
        folder: all.to_owned(),
        version: 1,
        info: "info",
        disk: "root.img",
        // Not used, because the source already says it
        origin: "origin",
    }
}

/// Deletes what nobody needs any more. Sessions that run are not affected.
///
/// The version that a channel names now always stays. The last one that somebody has used stays too, because there may be
/// no internet when it is needed again.
pub fn clean(all: &Path) -> Result<()> {
    memory::clean(all)?;
    let newest = newest(all)?;
    hotdesk_prepared::clean(&store(all), &|entries| outdated(entries, &newest, UNUSED))
}

fn newest(all: &Path) -> Result<Vec<Vec<u8>>> {
    let versions = memory::newest(all)?;
    Ok(versions.iter().map(|version| info(version)).collect())
}

fn outdated<'a>(entries: &'a [Entry], newest: &[Vec<u8>], limit: Duration) -> Vec<&'a Entry> {
    let entries = entries.iter().skip(1);
    entries
        .filter(|entry| entry.unused() > limit && !newest.contains(&entry.info))
        .collect()
}

/// How much all installed agents take on the host, in bytes
pub fn space(all: &Path) -> Result<u64> {
    let installed = hotdesk_prepared::all(&store(all))?;
    Ok(hotdesk_prepared::space(&installed))
}

/// What [`clean`] would delete if this was the longest time without use, by source
pub fn unused(all: &Path, limit: Duration) -> Result<Vec<(Owner, Vec<Entry>)>> {
    let newest = newest(all)?;
    let mut unused = hotdesk_prepared::all(&store(all))?;
    for (_, entries) in &mut unused {
        *entries = outdated(entries, &newest, limit)
            .into_iter()
            .cloned()
            .collect();
    }
    unused.retain(|(_, entries)| !entries.is_empty());
    Ok(unused)
}

/// Deletes these agents, except for those that somebody has used in the meantime. If something is being installed from the
/// same source, they stay as well. Returns how much they took, in bytes.
pub fn delete(all: &Path, unused: &[(Owner, Vec<Entry>)]) -> Result<u64> {
    let mut space = 0;
    for (source, entries) in unused {
        let is_wanted = |entry: &Entry| entries.contains(entry);
        let deleted = hotdesk_prepared::delete(&store(all), source, &is_wanted)?;
        space += deleted.unwrap_or_default();
    }
    Ok(space)
}

/// Shows the disk in the VM, and makes `program` available for everyone. That is a name and its place in the VM.
/// `script` is what else has to happen before the program can run.
pub fn rule((name, place): (&str, &Path), script: &str) -> Rule {
    let mount = hotdesk_disk_mount::script(SERIAL, FOLDER, READ_ONLY);
    let command = format!("/usr/local/bin/{name}");
    let link = line("ln -sfn --", &[&place.to_string_lossy(), &command]);
    Rule::Script(mount + script + &link)
}

#[cfg(test)]
mod tests {
    use super::*;
    use anyhow::bail;
    use std::fs;

    const TURN: Turn = Turn {
        waiting: &|| {},
        stopped: &|| false,
    };

    #[test]
    fn an_agent_is_only_installed_once() {
        let all = tempfile::tempdir().unwrap();
        let installed = Installed::open(all.path(), "a").unwrap();
        assert_eq!(installed.find("1", Reason::Chosen).unwrap(), None);
        let create = |content: &'static str| {
            move |disk: &Path| {
                fs::write(disk, content)?;
                Ok(())
            }
        };
        let disk = installed
            .find_or_create("1", Reason::Chosen, &TURN, create("one"))
            .unwrap();
        assert_eq!(fs::read(&disk).unwrap(), b"one");
        let again = installed
            .find_or_create("1", Reason::Chosen, &TURN, |_| bail!("again"))
            .unwrap();
        assert_eq!(again, disk);
        assert_eq!(installed.find("1", Reason::Chosen).unwrap(), Some(disk));
        assert_eq!(installed.find("2", Reason::Chosen).unwrap(), None);
        let other = Installed::open(all.path(), "b").unwrap();
        assert_eq!(other.find("1", Reason::Chosen).unwrap(), None);
    }

    #[test]
    fn a_failure_leaves_nothing() {
        let all = tempfile::tempdir().unwrap();
        let installed = Installed::open(all.path(), "a").unwrap();
        let result = installed.find_or_create("1", Reason::Chosen, &TURN, |disk| {
            fs::write(disk, "half")?;
            bail!("the connection was lost")
        });
        assert!(result.is_err());
        assert_eq!(installed.find("1", Reason::Chosen).unwrap(), None);
        let folder = fs::read_dir(all.path()).unwrap().next().unwrap().unwrap();
        let left = fs::read_dir(folder.path()).unwrap();
        let mut left: Vec<_> = left.map(|entry| entry.unwrap().file_name()).collect();
        left.sort();
        assert_eq!(left, ["lock", "project"]);
    }

    /// The versions that are installed after cleaning
    fn left(all: &Path, versions: &[&str]) -> Vec<String> {
        clean(all).unwrap();
        let left = versions.iter().copied();
        let left = left.filter(|version| Installed::has(all, "a", version).unwrap());
        left.map(str::to_owned).collect()
    }

    fn install(installed: &Installed, id: &str, reason: Reason) {
        let create = |disk: &Path| Ok(fs::write(disk, "")?);
        installed.find_or_create(id, reason, &TURN, create).unwrap();
    }

    /// As if this much time has passed for all versions
    fn wait(installed: &Installed, time: Duration) {
        for folder in installed.0.entries().unwrap() {
            let info = folder.disk().unwrap().with_file_name("info");
            let used = fs::metadata(&info).unwrap().modified().unwrap();
            folder.set_used(used - time).unwrap();
        }
    }

    const DAY: Duration = Duration::from_hours(24);

    #[test]
    fn updates_do_not_delete_what_somebody_has_chosen() {
        let all = tempfile::tempdir().unwrap();
        let installed = Installed::open(all.path(), "a").unwrap();
        let (latest, stable) = (
            Memory::new(all.path(), "a-latest"),
            Memory::new(all.path(), "a-stable"),
        );
        install(&installed, "stable", Reason::Newest);
        stable.succeed("stable").unwrap();
        for exact in ["e1", "e2", "e3", "e4", "e5"] {
            install(&installed, exact, Reason::Chosen);
        }
        let all_versions = [
            "stable", "e1", "e2", "e3", "e4", "e5", "l1", "l2", "l3", "l4", "l5", "l6",
        ];
        for new in ["l1", "l2", "l3", "l4", "l5", "l6"] {
            wait(&installed, DAY + Duration::from_hours(1));
            install(&installed, new, Reason::Newest);
            latest.succeed(new).unwrap();
            // Of the old ones, only those of the last day are left.
            let expected = ["stable", "e1", "e2", "e3", "e4", "e5", new];
            assert_eq!(left(all.path(), &all_versions), expected);
        }

        // One is still used, but not as a channel.
        wait(&installed, 25 * DAY);
        installed.find("e2", Reason::Chosen).unwrap().unwrap();
        installed.find("l6", Reason::Newest).unwrap().unwrap();
        assert_eq!(left(all.path(), &all_versions), ["stable", "e2", "l6"]);
        // The last one stays.
        wait(&installed, 100 * DAY);
        assert_eq!(left(all.path(), &all_versions), ["stable", "e2", "l6"]);
    }

    #[test]
    fn a_session_can_still_start_with_a_version_that_was_just_replaced() {
        let all = tempfile::tempdir().unwrap();
        let installed = Installed::open(all.path(), "a").unwrap();
        let latest = Memory::new(all.path(), "a-latest");
        install(&installed, "1", Reason::Newest);
        latest.succeed("1").unwrap();
        wait(&installed, 10 * DAY);
        installed.find("1", Reason::Newest).unwrap().unwrap();
        install(&installed, "2", Reason::Newest);
        latest.succeed("2").unwrap();
        assert_eq!(left(all.path(), &["1", "2"]), ["1", "2"]);
        wait(&installed, DAY + Duration::from_hours(1));
        assert_eq!(left(all.path(), &["1", "2"]), ["2"]);
    }

    #[test]
    fn a_choice_of_a_version_from_a_channel_counts() {
        let all = tempfile::tempdir().unwrap();
        let installed = Installed::open(all.path(), "a").unwrap();
        install(&installed, "1", Reason::Newest);
        install(&installed, "1", Reason::Chosen);
        install(&installed, "2", Reason::Newest);
        wait(&installed, 2 * DAY);
        assert_eq!(left(all.path(), &["1", "2"]), ["1"]);
    }

    #[test]
    fn asking_whether_something_is_there_changes_nothing() {
        let all = tempfile::tempdir().unwrap();
        assert!(!Installed::has(all.path(), "a", "1").unwrap());
        assert_eq!(fs::read_dir(all.path()).unwrap().count(), 0);
    }

    #[test]
    fn unused_versions_can_be_deleted_earlier() {
        let all = tempfile::tempdir().unwrap();
        assert_eq!(unused(all.path(), DAY).unwrap(), []);
        let installed = Installed::open(all.path(), "a").unwrap();
        let versions = ["old", "exact", "channel", "last"];
        for version in versions {
            install(&installed, version, Reason::Chosen);
        }
        Memory::new(all.path(), "a-latest")
            .succeed("channel")
            .unwrap();
        wait(&installed, 3 * DAY);
        installed.find("last", Reason::Chosen).unwrap().unwrap();
        assert_eq!(left(all.path(), &versions), versions);
        assert_eq!(unused(all.path(), 4 * DAY).unwrap(), []);

        let found = unused(all.path(), 2 * DAY).unwrap();
        assert_eq!(found[0].1.len(), 2);
        // Somebody needs one of them again.
        installed.find("exact", Reason::Chosen).unwrap().unwrap();
        delete(all.path(), &found).unwrap();
        assert_eq!(left(all.path(), &versions), ["exact", "channel", "last"]);
        assert!(space(all.path()).unwrap() > 0);
    }
}

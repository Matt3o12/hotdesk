//! Remembers the updated systems for VMs, and which one new sessions use.
//!
//! Each update starts from the image that hotdesk brings, so its results only belong to this image. After a new version of
//! hotdesk with another image, everything starts again: nothing is updated, nothing has failed, and nothing is paused.
//!
//! A session gets a clone of a system, so a system can be deleted at any time. Next to the systems of an image is a file
//! that says which one counts, see [`State`]. This does not know how a system is updated.

use std::{
    path::{Path, PathBuf},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use anyhow::{Context, Result};
use hotdesk_prepared::{Entry, Prepared, Preparing, Store};
use hotdesk_stored::{self as stored, Owner};
use serde::{Deserialize, Serialize};

/// How long the last look for updates counts
const FRESH: Duration = Duration::from_hours(24);

/// After a failure, for example without internet
const RETRY: Duration = Duration::from_hours(1);

/// A system that was replaced, or that nobody uses, stays for this long.
const KEEP: Duration = Duration::from_hours(24);

/// Before this, a failure or a pause is not worth a message at each start.
const WORRYING: Duration = Duration::from_hours(7 * 24);

/// Changing the state takes a moment.
const CHANGING: Duration = Duration::from_secs(5);

const STATE: &str = "state.json";
const STATE_LOCK: &str = "state.lock";
const MAX_STATE: u64 = 1 << 20;

/// The systems that belong to one image. Nothing is created before there is something to remember.
#[derive(Debug, Clone)]
pub struct Systems {
    cache: PathBuf,
    image: PathBuf,
}

/// An updated system
#[derive(Debug, Clone)]
pub struct System {
    pub disk: PathBuf,
    /// The packages that were installed since the image, by the names of their files in Debian's archive
    pub packages: Vec<String>,
    /// In seconds since 1970
    pub date: u64,
    entry: Entry,
}

/// What is stored with the disk
#[derive(Debug, Serialize, Deserialize)]
struct Info {
    packages: Vec<String>,
    date: u64,
}

/// All times are in seconds since 1970.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct State {
    /// The name of the system that counts. Without one, it is that of the image.
    current: Option<String>,
    /// How new the security updates of that system are
    pub checked: Option<u64>,
    /// When hotdesk has looked for updates for the first time
    started: Option<u64>,
    /// When it is time to look again
    next: u64,
    /// Why the last attempt has failed
    pub error: Option<String>,
    /// The packages whose updates the last attempt could not install, because they do not fit to the image
    pub held: Vec<String>,
    /// Since when only the user updates the system, because they have gone back to an older one
    paused: Option<u64>,
}

/// Why security updates have been missing for so long that everybody should know
#[derive(Debug, PartialEq, Eq)]
pub enum Worry<'a> {
    /// They fail for this reason.
    Failing(&'a str),
    /// The user has gone back to an older system.
    Paused,
}

/// Who wants an update
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cause {
    /// It is time for it.
    Daily,
    /// The user has asked for it. This also ends a pause.
    User,
}

impl State {
    /// Whether it is time to look for updates
    fn is_due_at(&self, now: u64) -> bool {
        // If it is further away, somebody has changed the clock.
        !self.is_paused() && (now >= self.next || self.next > now + FRESH.as_secs())
    }

    /// Whether the user has gone back to an older system, so that only they update it
    pub fn is_paused(&self) -> bool {
        self.paused.is_some()
    }

    /// Not if nobody has tried to update the system.
    pub fn worry(&self) -> Option<Worry<'_>> {
        self.worry_at(now())
    }

    fn worry_at(&self, now: u64) -> Option<Worry<'_>> {
        let (since, worry) = if let Some(paused) = self.paused {
            (paused, Worry::Paused)
        } else {
            let good = self.checked.max(self.started).unwrap_or(now);
            (good, Worry::Failing(self.error.as_deref()?))
        };
        (now.saturating_sub(since) > WORRYING.as_secs()).then_some(worry)
    }
}

impl Systems {
    /// `cache` is the folder for everything that hotdesk stores, and `image` that of the image.
    pub fn new(cache: &Path, image: &Path) -> Result<Self> {
        let image = image
            .canonicalize()
            .with_context(|| format!("cannot find the image {}", image.display()))?;
        Ok(Self {
            cache: cache.to_owned(),
            image,
        })
    }

    /// What is known. Something that nobody can read is like nothing, because it is easy to find out again.
    pub fn state(&self) -> Result<State> {
        let Some(prepared) = self.existing() else {
            return Ok(State::default());
        };
        let mut state = read(&prepared);
        state.forget_lost(&systems(&prepared)?);
        Ok(state)
    }

    /// The system for new sessions, unless it is that of the image. Changes nothing.
    pub fn current(&self) -> Result<Option<System>> {
        let Some(prepared) = self.existing() else {
            return Ok(None);
        };
        let Some(name) = read(&prepared).current else {
            return Ok(None);
        };
        Ok(systems(&prepared)?
            .into_iter()
            .find(|system| system.entry.name() == name))
    }

    /// The same for a session that starts, so that it is not deleted.
    pub fn for_session(&self) -> Result<Option<System>> {
        // One that was just deleted by somebody else does not count.
        Ok(self
            .current()?
            .filter(|system| system.entry.touch().is_ok()))
    }

    /// Whether it is time to look for updates
    pub fn is_due(&self) -> Result<bool> {
        Ok(self.state()?.is_due_at(now()))
    }

    /// Creates what is missing for changes.
    pub fn open(&self) -> Result<Opened> {
        Prepared::open(&self.store(), &self.owner()).map(Opened)
    }

    fn existing(&self) -> Option<Prepared> {
        Prepared::existing(&self.store(), &self.owner())
    }

    fn owner(&self) -> Owner {
        Owner::Project(self.image.clone())
    }

    fn store(&self) -> Store {
        store(&self.cache)
    }
}

/// The same systems, for somebody who changes something
#[derive(Debug)]
pub struct Opened(Prepared);

impl Opened {
    /// Waits until nobody else updates the system. See [`Prepared::lock`].
    pub fn lock(&self, waiting: &dyn Fn(), stopped: &dyn Fn() -> bool) -> Result<Updating<'_>> {
        let lock = self.0.lock(waiting, stopped)?;
        Ok(Updating { opened: self, lock })
    }

    /// Goes back to the system from before the last update, or to that of the image if there is none, which is no
    /// system here. From now on, only the user updates it. An update that runs at the moment has no effect.
    pub fn roll_back(&self) -> Result<Option<System>> {
        self.change(|state| {
            let mut older = None;
            if let Some(current) = state.current.take() {
                for system in systems(&self.0)? {
                    let name = system.entry.name();
                    if name == current {
                        // It causes problems, and the next time has to lead to one that is still older.
                        system.entry.delete()?;
                    } else if name < current.as_str()
                        && older
                            .as_ref()
                            .is_none_or(|other: &System| other.entry.name() < name)
                    {
                        older = Some(system);
                    }
                }
            }
            state.current = older.as_ref().map(System::name);
            state.checked = older.as_ref().map(|system| system.date);
            state.error = None;
            state.held = Vec::new();
            state.paused.get_or_insert_with(now);
            Ok(older)
        })
    }

    fn change<T>(&self, change: impl FnOnce(&mut State) -> Result<T>) -> Result<T> {
        let folder = self.0.folder();
        let _lock = stored::lock(&folder.join(STATE_LOCK), CHANGING)?;
        let mut state = read(&self.0);
        let result = change(&mut state)?;
        stored::write(&folder.join(STATE), &serde_json::to_vec(&state)?)?;
        Ok(result)
    }
}

/// The right to update the system. It ends when this is dropped, or with the process.
#[derive(Debug)]
pub struct Updating<'a> {
    opened: &'a Opened,
    lock: Preparing<'a>,
}

impl Updating<'_> {
    /// An empty folder for files that are needed on the way, see [`Preparing::work`].
    pub fn work(&self) -> Result<PathBuf> {
        self.lock.work()
    }

    /// Remembers that somebody looks for updates now. If nobody hears of it again, others only try the same after a
    /// while.
    pub fn begin(&self, cause: Cause) -> Result<()> {
        self.opened.change(|state| {
            state.forget_lost(&systems(&self.opened.0)?);
            if cause == Cause::User {
                state.paused = None;
            }
            state.started.get_or_insert_with(now);
            state.next = now() + RETRY.as_secs();
            // An earlier error stays, because nobody would hear of it if this attempt is interrupted.
            Ok(())
        })
    }

    /// There is nothing newer than the current system, except for the updates of the `held` packages.
    pub fn confirm(&self, held: Vec<String>) -> Result<()> {
        self.opened.change(|state| {
            // After a rollback in the meantime, it is no longer the current one.
            if !state.is_paused() {
                state.succeed(now(), held);
            }
            Ok(())
        })
    }

    pub fn fail(&self, error: &str) -> Result<()> {
        self.opened.change(|state| {
            state.next = now() + RETRY.as_secs();
            state.error = Some(error.to_owned());
            Ok(())
        })
    }

    /// New sessions use the system on this disk from now on. It has to be in [`Updating::work`]. Returns false if the user
    /// has rolled back an update since the start, so that it is not used.
    pub fn save(&self, disk: &Path, packages: Vec<String>, held: Vec<String>) -> Result<bool> {
        let date = now();
        let info = serde_json::to_vec(&Info { packages, date })?;
        let new = self.lock.save(Some(disk), &info)?;
        let is_used = self.opened.change(|state| {
            if state.is_paused() {
                return Ok(false);
            }
            // The old one stays for a while from now on, whenever it was used.
            for old in self.opened.0.entries()? {
                if state.current.as_deref() == Some(old.name()) {
                    old.touch()?;
                }
            }
            state.current = Some(new.name().to_owned());
            state.succeed(date, held);
            Ok(true)
        })?;
        if !is_used {
            new.delete()?;
        }
        Ok(is_used)
    }
}

impl State {
    /// Somebody may have deleted the current system. Then everything starts again, but a pause stays.
    fn forget_lost(&mut self, systems: &[System]) {
        let is_current = |system: &System| Some(system.entry.name()) == self.current.as_deref();
        if self.current.is_some() && !systems.iter().any(is_current) {
            self.current = None;
            self.checked = None;
            self.started = None;
            self.next = 0;
        }
    }

    fn succeed(&mut self, now: u64, held: Vec<String>) {
        self.held = held;
        self.checked = Some(now);
        self.next = now + FRESH.as_secs();
        self.error = None;
    }
}

impl System {
    /// Tells it apart from others of the same image.
    fn name(&self) -> String {
        self.entry.name().to_owned()
    }
}

/// What the systems of all images take, in bytes
pub fn space(cache: &Path) -> Result<u64> {
    let all = hotdesk_prepared::all(&store(cache))?;
    let entries = all.iter().flat_map(|(_, entries)| entries);
    Ok(entries.map(Entry::space).sum())
}

/// What [`clean`] would delete if this was the longest time without use, by image. Never the system that new sessions use.
pub fn unused(cache: &Path, limit: Duration) -> Result<Vec<(Owner, Vec<Entry>)>> {
    let mut unused = hotdesk_prepared::all(&store(cache))?;
    for (image, entries) in &mut unused {
        let current = current(cache, image);
        let outdated = outdated(entries, limit).into_iter();
        *entries = outdated
            .filter(|entry| current.as_deref() != Some(entry.name()))
            .cloned()
            .collect();
    }
    unused.retain(|(_, entries)| !entries.is_empty());
    Ok(unused)
}

/// Deletes these systems, except for those that somebody has used in the meantime, or that new sessions use since a
/// rollback. During an update, they stay as well. Returns how much they took, in bytes.
pub fn delete(cache: &Path, unused: &[(Owner, Vec<Entry>)]) -> Result<u64> {
    let mut space = 0;
    for (image, entries) in unused {
        let current = current(cache, image);
        let is_wanted =
            |entry: &Entry| entries.contains(entry) && current.as_deref() != Some(entry.name());
        let deleted = hotdesk_prepared::delete(&store(cache), image, &is_wanted)?;
        space += deleted.unwrap_or_default();
    }
    Ok(space)
}

/// The name of the system that new sessions use, unless it is that of the image
fn current(cache: &Path, image: &Owner) -> Option<String> {
    let prepared = Prepared::existing(&store(cache), image)?;
    read(&prepared).current
}

fn outdated(entries: &[Entry], limit: Duration) -> Vec<&Entry> {
    let entries = entries.iter();
    entries.filter(|entry| entry.unused() > limit).collect()
}

/// Deletes the systems of all images that were replaced or that nobody uses. Sessions that run are not affected. Whoever
/// comes back after a while gets the last one, because a session uses it before it cleans up.
pub fn clean(cache: &Path) -> Result<()> {
    hotdesk_prepared::clean(&store(cache), &|entries| outdated(entries, KEEP))
}

fn store(cache: &Path) -> Store {
    Store {
        folder: cache.join("systems"),
        version: 1,
        info: "info.json",
        disk: "root.img",
        origin: "origin",
    }
}

fn read(prepared: &Prepared) -> State {
    let state = stored::read(&prepared.folder().join(STATE), MAX_STATE);
    let state = state.ok().flatten();
    state
        .and_then(|state| serde_json::from_slice(&state).ok())
        .unwrap_or_default()
}

fn systems(prepared: &Prepared) -> Result<Vec<System>> {
    let entries = prepared.entries()?.into_iter();
    let system = |entry: Entry| {
        let Info { packages, date } = serde_json::from_slice(&entry.info).ok()?;
        Some(System {
            disk: entry.disk()?,
            packages,
            date,
            entry,
        })
    };
    Ok(entries.filter_map(system).collect())
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |time| time.as_secs())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use tempfile::TempDir;

    const HOUR: u64 = 3600;

    struct Setup {
        folder: TempDir,
        systems: Systems,
    }

    impl Setup {
        fn new() -> Self {
            let folder = tempfile::tempdir().unwrap();
            let systems = Self::of_image(&folder, "image");
            Self { folder, systems }
        }

        fn of_image(folder: &TempDir, image: &str) -> Systems {
            let image = folder.path().join(image);
            fs::create_dir(&image).unwrap();
            Systems::new(folder.path(), &image).unwrap()
        }

        fn open(&self) -> Opened {
            self.systems.open().unwrap()
        }

        /// Installs an update that only has this package.
        fn update(&self, cause: Cause, package: &str) -> bool {
            let opened = self.open();
            let updating = opened.lock(&|| {}, &|| false).unwrap();
            updating.begin(cause).unwrap();
            save(&updating, package)
        }

        /// The packages of the current system
        fn current(&self) -> Option<Vec<String>> {
            let system = self.systems.for_session().unwrap()?;
            let content = fs::read_to_string(&system.disk).unwrap();
            assert_eq!([content], system.packages[..]);
            Some(system.packages)
        }

        /// How many systems there are
        fn count(&self) -> usize {
            self.open().0.entries().unwrap().len()
        }

        /// As if nobody had used any of them for this long
        fn wait(&self, hours: u64) {
            for entry in self.open().0.entries().unwrap() {
                let time = SystemTime::now() - Duration::from_hours(hours);
                entry.set_used(time).unwrap();
            }
        }
    }

    fn save(updating: &Updating, package: &str) -> bool {
        let disk = updating.work().unwrap().join("disk");
        fs::write(&disk, package).unwrap();
        updating
            .save(&disk, vec![package.to_owned()], Vec::new())
            .unwrap()
    }

    #[allow(clippy::unnecessary_wraps, reason = "to compare it")]
    fn just(package: &str) -> Option<Vec<String>> {
        Some(vec![package.to_owned()])
    }

    #[test]
    fn the_user_can_delete_what_was_replaced() {
        let setup = Setup::new();
        let cache = setup.folder.path();
        let unused = |hours| super::unused(cache, Duration::from_hours(hours)).unwrap();
        assert_eq!((unused(24), space(cache).unwrap()), (vec![], 0));
        for package in ["first", "second", "third"] {
            assert!(setup.update(Cause::User, package));
        }
        setup.wait(48);
        assert_eq!(unused(72), []);
        let listed = unused(24);
        assert_eq!(listed[0].1.len(), 2);
        let all = space(cache).unwrap();

        // In the meantime, the second one is needed again.
        setup.open().roll_back().unwrap();
        let deleted = delete(cache, &listed).unwrap();
        assert!(deleted > 0 && deleted < all);
        assert_eq!(setup.count(), 1);
        assert_eq!(setup.current(), just("second"));
    }

    #[test]
    fn asking_changes_nothing() {
        let setup = Setup::new();
        assert!(setup.systems.is_due().unwrap());
        assert!(setup.systems.current().unwrap().is_none());
        assert_eq!(setup.systems.state().unwrap(), State::default());
        clean(setup.folder.path()).unwrap();
        assert_eq!(fs::read_dir(setup.folder.path()).unwrap().count(), 1);
    }

    #[test]
    fn an_update_counts_for_a_day_and_a_failure_for_an_hour() {
        let setup = Setup::new();
        assert!(setup.update(Cause::Daily, "a"));
        assert_eq!(setup.current(), just("a"));
        assert!(!setup.systems.is_due().unwrap());
        let time = now();
        let state = setup.systems.state().unwrap();
        assert!(!state.is_due_at(time + 23 * HOUR));
        assert!(state.is_due_at(time + 25 * HOUR));
        // The clock was wrong when it was written.
        assert!(state.is_due_at(time - 2 * HOUR));

        let opened = setup.open();
        let updating = opened.lock(&|| {}, &|| false).unwrap();
        updating.fail("no internet").unwrap();
        let state = setup.systems.state().unwrap();
        assert_eq!(state.error.as_deref(), Some("no internet"));
        assert_eq!(setup.current(), just("a"));
        assert!(!state.is_due_at(time + HOUR / 2));
        assert!(state.is_due_at(time + 2 * HOUR));
        // Only after a week without a success
        assert_eq!(state.worry_at(time + 6 * 24 * HOUR), None);
        assert_eq!(
            state.worry_at(time + 8 * 24 * HOUR),
            Some(Worry::Failing("no internet"))
        );

        updating.begin(Cause::Daily).unwrap();
        assert!(!setup.systems.is_due().unwrap());
        // Nobody would hear of it otherwise if this attempt is interrupted.
        let state = setup.systems.state().unwrap();
        assert_eq!(state.error.as_deref(), Some("no internet"));
        updating.confirm(vec!["b".to_owned()]).unwrap();
        let state = setup.systems.state().unwrap();
        assert_eq!(
            (state.error.as_ref(), &state.held[..]),
            (None, &["b".to_owned()][..])
        );
        assert!(!state.is_due_at(time + 23 * HOUR));
        assert_eq!(state.worry_at(time + 100 * 24 * HOUR), None);
    }

    #[test]
    fn a_new_computer_without_internet_is_only_worrying_after_a_week() {
        let setup = Setup::new();
        let opened = setup.open();
        let updating = opened.lock(&|| {}, &|| false).unwrap();
        updating.begin(Cause::Daily).unwrap();
        updating.fail("x").unwrap();
        let state = setup.systems.state().unwrap();
        assert_eq!(state.worry(), None);
        assert_eq!(
            state.worry_at(now() + 8 * 24 * HOUR),
            Some(Worry::Failing("x"))
        );
    }

    #[test]
    fn rolling_back_leads_to_the_image_and_pauses() {
        let setup = Setup::new();
        for package in ["a", "b", "c"] {
            assert!(setup.update(Cause::Daily, package));
        }
        let back = || setup.open().roll_back().unwrap();
        assert_eq!(back().unwrap().packages, ["b"]);
        assert_eq!(setup.current(), just("b"));
        assert_eq!(setup.count(), 2);
        let state = setup.systems.state().unwrap();
        assert!(state.is_paused() && !state.is_due_at(now() + 1000 * HOUR));
        // It is not the system that has caused problems.
        assert!(setup.update(Cause::User, "c"));
        assert!(!setup.systems.state().unwrap().is_paused());
        assert_eq!(back().unwrap().packages, ["b"]);
        assert_eq!(back().unwrap().packages, ["a"]);
        assert!(back().is_none());
        assert!(back().is_none());
        assert_eq!((setup.current(), setup.count()), (None, 0));
        assert_eq!(setup.systems.state().unwrap().checked, None);
    }

    #[test]
    fn a_pause_is_worrying_after_a_week() {
        const DAY: u64 = 24 * HOUR;
        let setup = Setup::new();
        for package in ["a", "b"] {
            setup.update(Cause::Daily, package);
        }
        let opened = setup.open();
        opened.roll_back().unwrap();
        let state = setup.systems.state().unwrap();
        assert_eq!(state.worry_at(now() + 6 * DAY), None);
        assert_eq!(state.worry_at(now() + 8 * DAY), Some(Worry::Paused));

        // Another rollback does not start the week again.
        opened
            .change(|state| {
                state.paused = Some(now() - 5 * DAY);
                Ok(())
            })
            .unwrap();
        opened.roll_back().unwrap();
        let state = setup.systems.state().unwrap();
        assert_eq!(state.worry_at(now() + DAY), None);
        assert_eq!(state.worry_at(now() + 3 * DAY), Some(Worry::Paused));

        setup.update(Cause::User, "b");
        let state = setup.systems.state().unwrap();
        assert_eq!(state.worry_at(now() + 100 * DAY), None);
    }

    #[test]
    fn a_rollback_wins_over_an_update_that_runs() {
        let setup = Setup::new();
        for cause in [Cause::Daily, Cause::User] {
            setup.update(Cause::User, "a");
            let opened = setup.open();
            let updating = opened.lock(&|| {}, &|| false).unwrap();
            updating.begin(cause).unwrap();
            assert!(setup.open().roll_back().unwrap().is_none());
            assert!(!save(&updating, "b"));
            updating.confirm(Vec::new()).unwrap();
            assert_eq!((setup.current(), setup.count()), (None, 0));
            let state = setup.systems.state().unwrap();
            assert!(state.is_paused());
            assert_eq!(state.checked, None);
        }
    }

    #[test]
    fn a_replaced_system_stays_for_a_day() {
        let setup = Setup::new();
        setup.update(Cause::Daily, "a");
        setup.wait(100);
        setup.update(Cause::Daily, "b");
        clean(setup.folder.path()).unwrap();
        assert_eq!(setup.count(), 2);
        setup.wait(25);
        assert_eq!(setup.current(), just("b"));
        clean(setup.folder.path()).unwrap();
        assert_eq!((setup.current(), setup.count()), (just("b"), 1));

        // Sessions do not use it, for example because updates are switched off.
        setup.wait(25);
        clean(setup.folder.path()).unwrap();
        assert_eq!((setup.current(), setup.count()), (None, 0));
        assert!(setup.systems.is_due().unwrap());
    }

    #[test]
    fn a_deleted_system_is_forgotten() {
        let setup = Setup::new();
        setup.update(Cause::Daily, "a");
        for entry in setup.open().0.entries().unwrap() {
            entry.delete().unwrap();
        }
        // Sessions no longer have its updates.
        assert_eq!(setup.systems.state().unwrap().checked, None);
        assert!(setup.systems.is_due().unwrap());
        let opened = setup.open();
        let updating = opened.lock(&|| {}, &|| false).unwrap();
        updating.begin(Cause::Daily).unwrap();
        updating.fail("no internet").unwrap();
        // Not each session tries it again.
        assert!(!setup.systems.is_due().unwrap());
        let state = setup.systems.state().unwrap();
        assert_eq!((state.checked, state.worry()), (None, None));
    }

    #[test]
    fn each_image_has_its_own() {
        let setup = Setup::new();
        setup.update(Cause::Daily, "a");
        setup.open().roll_back().unwrap();
        let other = Setup::of_image(&setup.folder, "other");
        assert!(other.is_due().unwrap());
        assert!(other.current().unwrap().is_none());
    }

    #[test]
    fn damage_is_like_nothing() {
        let setup = Setup::new();
        setup.update(Cause::Daily, "a");
        let file = setup.open().0.folder().join(STATE);
        fs::write(&file, "{").unwrap();
        assert_eq!(setup.current(), None);
        assert!(setup.systems.is_due().unwrap());
        assert!(setup.update(Cause::Daily, "b"));
        assert_eq!(setup.current(), just("b"));
    }
}

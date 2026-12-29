//! Keeps the state of agents that only VMs use.
//!
//! VMs write to it at any time, so nothing here follows a link in it. What hotdesk itself has to know is next to it,
//! where no VM sees it.
//!
//!   lock                       held for a moment by whoever creates, lists or deletes a state
//!   new                        a state that is being created
//!   deleted-<state>            one that is being deleted
//! A state is in `v1-<hash>`. The version counts for the name and for what is in the folder. The hash has no secret in it,
//! so what it stands for is in the folder as well, and has to match.
//!
//!   <state>/agent              the name of the agent
//!   <state>/project, ...       who shares it, see [`Owner`]
//!   <state>/lock               every session with this state holds it, together with the others
//!   <state>/content            what the VMs get

mod remove;
mod size;

use std::{
    fs::{self, DirBuilder, File, TryLockError},
    io::{self, ErrorKind},
    os::unix::fs::DirBuilderExt,
    path::{Path, PathBuf},
    thread::sleep,
    time::{Duration, Instant},
};

use anyhow::{Context, Result, bail, ensure};
use hotdesk_owner::Owner;
use sha3::{Digest, Sha3_256};

pub use crate::size::Size;

const VERSION: &str = "v1-";
const LOCK: &str = "lock";
const NEW: &str = "new";
const DELETED: &str = "deleted-";
const AGENT: &str = "agent";
const CONTENT: &str = "content";

/// Nobody holds the lock for long, except for somebody who has to end a VM first.
const LOCK_TIMEOUT: Duration = Duration::from_secs(10);

/// Which state it is
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Place {
    pub owner: Owner,
    /// The name of the agent. Different agents never share a state.
    pub agent: String,
}

/// A state that exists
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Found {
    pub place: Place,
    pub size: Size,
    pub is_used: bool,
}

/// As long as this exists, nobody can delete the state.
#[derive(Debug)]
pub struct InUse(#[expect(dead_code, reason = "the lock ends with it")] File);

/// All states, in one folder.
#[derive(Debug, Clone)]
pub struct States {
    folder: PathBuf,
}

impl Place {
    fn name(&self) -> String {
        // The name of an agent contains no zero.
        let text = [self.agent.as_bytes(), b"\0", &self.owner.text()].concat();
        format!("{VERSION}{:x}", Sha3_256::digest(text))
    }

    fn write(&self, folder: &Path) -> Result<()> {
        fs::write(folder.join(AGENT), &self.agent)?;
        self.owner.write(folder)
    }

    fn read(folder: &Path) -> Option<Self> {
        Some(Self {
            owner: Owner::read(folder)?,
            agent: fs::read_to_string(folder.join(AGENT)).ok()?,
        })
    }
}

impl States {
    /// The folder does not have to exist.
    pub fn new(folder: PathBuf) -> Self {
        Self { folder }
    }

    /// The folder that VMs get, whether it exists or not
    pub fn content(&self, place: &Place) -> PathBuf {
        self.of(place).join(CONTENT)
    }

    /// Whether the state has been created
    pub fn exists(&self, place: &Place) -> bool {
        self.of(place).exists()
    }

    /// Makes the state ready for a session. `fill` puts the first files into the folder of a new one. If it fails, there
    /// is no state.
    pub fn open(&self, place: &Place, fill: &dyn Fn(&Path) -> Result<()>) -> Result<InUse> {
        create_folder(&self.folder)?;
        let _lock = self.lock()?;
        let folder = self.of(place);
        if folder.symlink_metadata().is_ok() {
            check(&folder, place)?;
        } else {
            // One of them could be the state that the user expects.
            if let Some(other) = self.search()?.unknown.first() {
                bail!(
                    "{} is from another version of hotdesk, or damaged. A new state would hide what is in it. Use that \
                     version, or move the folder somewhere else",
                    other.display()
                );
            }
            let new = self.folder.join(NEW);
            // Left behind if this was interrupted. No VM has ever seen it.
            remove::tree(&new)?;
            create_folder(&new)?;
            place.write(&new)?;
            let content = new.join(CONTENT);
            create_folder(&content)?;
            fill(&content)?;
            // Without this, a power failure could leave a state with empty files, and nobody would know whose it is.
            sync(&new)
                .and_then(|()| fs::rename(&new, &folder))
                .and_then(|()| File::open(&self.folder)?.sync_all())
                .with_context(|| format!("cannot create {}", folder.display()))?;
        }
        let lock = open_lock(&folder)?;
        // Only somebody with the other lock can have it for himself.
        lock.try_lock_shared()
            .with_context(|| format!("cannot use {}", folder.display()))?;
        Ok(InUse(lock))
    }

    /// All states: first what several projects share, then sorted by project.
    pub fn list(&self) -> Result<Vec<Found>> {
        let mut found = Vec::new();
        for place in self.places()? {
            let folder = self.of(&place);
            let is_used = {
                // Without this lock, a session that starts just now would fail.
                let _lock = self.lock()?;
                match open_lock(&folder) {
                    Ok(lock) => matches!(lock.try_lock(), Err(TryLockError::WouldBlock)),
                    // Somebody has just deleted it.
                    Err(_) if !folder.exists() => continue,
                    Err(error) => return Err(error),
                }
            };
            found.push(Found {
                size: size::of(&folder.join(CONTENT)),
                place,
                is_used,
            });
        }
        Ok(found)
    }

    /// Which states there are, in the same order
    pub fn places(&self) -> Result<Vec<Place>> {
        Ok(self.search()?.places)
    }

    /// Folders that nobody uses or deletes, because it is not certain whose state is in them
    pub fn unknown(&self) -> Result<Vec<PathBuf>> {
        Ok(self.search()?.unknown)
    }

    fn search(&self) -> Result<Search> {
        let mut search = Search::default();
        let entries = match fs::read_dir(&self.folder) {
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(search),
            entries => entries.with_context(|| format!("cannot read {}", self.folder.display()))?,
        };
        for entry in entries {
            let folder = entry?.path();
            let name = folder.file_name().unwrap_or_default();
            // Files such as the lock, and what is not complete
            if [LOCK, NEW].iter().any(|other| name == *other)
                || [DELETED, "."]
                    .iter()
                    .any(|start| name.as_encoded_bytes().starts_with(start.as_bytes()))
            {
                continue;
            }
            match Place::read(&folder) {
                Some(place) if name == place.name().as_str() => search.places.push(place),
                // Somebody has just deleted it.
                _ if folder.symlink_metadata().is_err() => {}
                _ => search.unknown.push(folder),
            }
        }
        let places = &mut search.places;
        places.sort_by(|a, b| (a.owner.project(), a).cmp(&(b.owner.project(), b)));
        search.unknown.sort();
        Ok(search)
    }

    /// Deletes states, or none of them if a session uses one. `end_others` has to end VMs whose hotdesk is gone, because
    /// they still write to their state. No session can start with one of the states while it runs.
    pub fn delete(&self, places: &[Place], end_others: &dyn Fn() -> Result<()>) -> Result<()> {
        if !self.folder.exists() {
            return Ok(());
        }
        {
            let _lock = self.lock()?;
            let mut held = Vec::new();
            for place in places {
                let folder = self.of(place);
                if folder.symlink_metadata().is_err() {
                    continue;
                }
                check(&folder, place)?;
                let lock = open_lock(&folder)?;
                match lock.try_lock() {
                    Ok(()) => held.push((folder, lock)),
                    Err(TryLockError::WouldBlock) => {
                        bail!("a session uses it. End the session first, 'hotdesk list' shows it")
                    }
                    Err(TryLockError::Error(error)) => return Err(error.into()),
                }
            }
            end_others()?;
            for (folder, _) in &held {
                let name = folder.file_name().unwrap_or_default().to_string_lossy();
                let deleted = self.folder.join(format!("{DELETED}{name}"));
                remove::tree(&deleted)?;
                fs::rename(folder, &deleted)
                    .with_context(|| format!("cannot delete {}", folder.display()))?;
            }
        }
        // Nobody has to wait for this.
        self.finish_deletions()
    }

    /// Deletes what is left if somebody has interrupted this before. The user has agreed to that, and no VM has it.
    pub fn finish_deletions(&self) -> Result<()> {
        let entries = match fs::read_dir(&self.folder) {
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(()),
            entries => entries.with_context(|| format!("cannot read {}", self.folder.display()))?,
        };
        for entry in entries {
            let entry = entry?;
            if entry
                .file_name()
                .as_encoded_bytes()
                .starts_with(DELETED.as_bytes())
            {
                let path = entry.path();
                remove::tree(&path).with_context(|| {
                    format!(
                        "no session gets the state again, but not all of {} can be deleted",
                        path.display()
                    )
                })?;
            }
        }
        Ok(())
    }

    fn of(&self, place: &Place) -> PathBuf {
        self.folder.join(place.name())
    }

    fn lock(&self) -> Result<File> {
        let lock = open_lock(&self.folder)?;
        let start = Instant::now();
        loop {
            match lock.try_lock() {
                Ok(()) => return Ok(lock),
                Err(TryLockError::WouldBlock) => {}
                Err(TryLockError::Error(error)) => return Err(error.into()),
            }
            ensure!(
                start.elapsed() < LOCK_TIMEOUT,
                "another hotdesk has used the states in {} for too long",
                self.folder.display()
            );
            sleep(Duration::from_millis(5));
        }
    }
}

/// What is in the folder with all states
#[derive(Default)]
struct Search {
    places: Vec<Place>,
    unknown: Vec<PathBuf>,
}

/// Fails if this is the state of somebody else.
fn check(folder: &Path, place: &Place) -> Result<()> {
    ensure!(
        Place::read(folder).as_ref() == Some(place),
        "{} does not say that it belongs to this state, so hotdesk neither uses nor deletes it",
        folder.display()
    );
    Ok(())
}

fn open_lock(folder: &Path) -> Result<File> {
    let path = folder.join(LOCK);
    let mut options = File::options();
    options.write(true).create(true).truncate(false);
    options
        .open(&path)
        .with_context(|| format!("cannot open {}", path.display()))
}

/// Writes everything in a folder to the disk. No VM has seen it yet, so there are no links to anything else.
fn sync(folder: &Path) -> io::Result<()> {
    for entry in fs::read_dir(folder)? {
        let entry = entry?;
        if entry.file_type()?.is_dir() {
            sync(&entry.path())?;
        } else {
            File::open(entry.path())?.sync_all()?;
        }
    }
    File::open(folder)?.sync_all()
}

fn create_folder(folder: &Path) -> Result<()> {
    DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(folder)
        .with_context(|| format!("cannot create {}", folder.display()))
}

#[cfg(test)]
mod tests;

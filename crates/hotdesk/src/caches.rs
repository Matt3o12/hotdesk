//! The caches of a session, and the commands to look after all that exist.

use std::{
    cell::RefCell,
    collections::BTreeMap,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use anyhow::{Context, Error, Result};
use hotdesk_cache::{Caches, Owner, Places, Ticket};
use hotdesk_config::{Cache, Config, Key, Kind, Section, Source};
use hotdesk_folders::{Folders, NOWHERE};
use hotdesk_notice::notice;
use hotdesk_rules::{COPIED, HOME, Kept, Plan, Rule, key_title};
use hotdesk_session::Signals;
use hotdesk_stored::{InUse, Missing};
use hotdesk_vm::check_devices;
use tracing::{debug, info};

use crate::{cli::SHELL, owners::KnownWorktrees, settings::Settings};

/// Nobody should have to wait for this at the end of a session. Even a large disk takes less.
const CLEANING: Duration = Duration::from_millis(500);

/// The caches that the configuration lists. `others` are rules that they have to fit to.
pub fn rules(config: &Config, folders: &Folders, others: &[Rule]) -> Result<Vec<Rule>> {
    let git_dirs: Vec<_> = folders
        .repositories
        .iter()
        .flat_map(|repository| [repository.git_dir.clone(), repository.common_dir.clone()])
        .collect();
    let places = Places {
        project: &folders.project,
        current: &folders.current,
        git_dirs: &git_dirs,
    };
    let rules = config.caches.active();
    let rules = rules
        .map(|(name, cache, source)| {
            rule(name, cache, source, |extension| {
                let key = key(cache, folders.repository().is_some());
                hotdesk_cache::rule(name, &cache.path, &key, extension, &places)
            })
        })
        .collect::<Result<Vec<_>>>()?;
    // The session does this again with everything that it gets, but only after preparing a dev shell. Most
    // mistakes show here already.
    let plan = Plan::new([&folders.rules, others, &rules].concat())?;
    let disks = plan.kept().len();
    if disks > 1 {
        check_devices(plan.devices(), disks)?;
    }
    Ok(rules)
}

/// Caches with the same one share a disk.
fn key(cache: &Cache, has_worktrees: bool) -> String {
    match &cache.key {
        // Then it is the same, and shares the disk with the others.
        Key::Worktree if !has_worktrees => Key::Repo.to_string(),
        Key::Worktree if cache.is_copied => COPIED.to_owned(),
        key => key.to_string(),
    }
}

fn rule(
    name: &str,
    cache: &Cache,
    source: &Source,
    copy: impl FnOnce(Option<&'static str>) -> Result<Rule>,
) -> Result<Rule> {
    let extension = match source {
        Source::Extension(extension) => Some(*extension),
        _ => None,
    };
    let mut rule = match cache.kind {
        Kind::Copy => copy(extension),
    };
    // An extension is in no file, and the message names it.
    if extension.is_none() {
        rule = rule.with_context(|| format!("in the configuration in {source}"));
        if let Ok(Rule::Cache(cache)) = &mut rule {
            cache.file = Some(source.to_string());
        }
    }
    Section::Caches.explain(name, rule)
}

/// Whether the cache is only possible in a certain project. Nothing can be said about its place without that.
pub fn needs_project(cache: &Cache) -> bool {
    cache.path.starts_with('/') && !Path::new(&cache.path).starts_with(HOME)
}

/// Where the caches will be in any project, as far as this is known. Does not look at this computer.
pub fn places(config: &Config) -> Result<Vec<Rule>> {
    let caches = config.caches.active();
    let rules = caches.map(|(name, cache, source)| {
        let project = if needs_project(cache) {
            // The largest one that can contain it
            Path::new(&cache.path).parent().unwrap_or(Path::new("/"))
        } else {
            Path::new(NOWHERE)
        };
        let places = Places {
            project,
            current: project,
            git_dirs: &[],
        };
        rule(name, cache, source, |extension| {
            hotdesk_cache::rule_anywhere(name, &cache.path, &key(cache, true), extension, &places)
        })
    });
    rules.collect()
}

fn all(settings: &Settings) -> Caches {
    caches_in(&settings.cache)
}

pub fn caches_in(cache: &Path) -> Caches {
    Caches::new(cache.join("caches"))
}

/// The disks with the caches for one session, and those with what services have stored.
pub struct Disks<'a> {
    caches: Caches,
    folders: &'a Folders,
    /// Whom caches with the key `:profile` belong to
    profile: String,
    mke2fs: &'a Path,
    tickets: RefCell<BTreeMap<Owner, Ticket>>,
}

impl<'a> Disks<'a> {
    pub fn new(settings: &'a Settings, folders: &'a Folders, profile: Option<&str>) -> Self {
        Self {
            caches: all(settings),
            folders,
            // No profile can have this name.
            profile: profile.unwrap_or(SHELL).to_owned(),
            mke2fs: &settings.mke2fs,
            tickets: RefCell::default(),
        }
    }

    /// The key of caches comes from [`rules`].
    fn owner(&self, kept: Kept) -> Result<Owner> {
        // An agent cannot make a project pass for another one.
        let project = self.folders.identity().to_owned();
        let key = match kept {
            Kept::Caches(key) => key,
            Kept::ServiceData(data) => {
                let name = data.name.to_owned();
                return Ok(Owner::Service { project, name });
            }
        };
        let worktree = |is_copied| Owner::Worktree {
            project: project.clone(),
            folder: self.folders.project.clone(),
            is_copied,
        };
        if key == COPIED {
            return Ok(worktree(true));
        }
        Ok(match key.parse().map_err(Error::msg)? {
            Key::Repo => Owner::Project(project),
            Key::Worktree => worktree(false),
            Key::Profile => Owner::Profile(self.profile.clone()),
            key @ (Key::Global | Key::Own(_)) => Owner::Key(key.to_string()),
        })
    }

    pub fn open(&self, kept: Kept, disk: &Path) -> Result<()> {
        let owner = self.owner(kept)?;
        debug!("providing {}", which(kept));
        let ticket = self
            .caches
            .open(&owner, disk, self.mke2fs)
            .context("cannot provide the caches")?;
        self.tickets.borrow_mut().insert(owner, ticket);
        Ok(())
    }

    pub fn keep(&self, kept: Kept, disk: &Path) -> Result<()> {
        info!("saving {}", which(kept));
        let tickets = self.tickets.borrow();
        if let Some(ticket) = tickets.get(&self.owner(kept)?)
            && !self.caches.save(ticket, disk)?
        {
            let which = match kept {
                Kept::ServiceData(data) => data.title.to_owned(),
                Kept::Caches(key) if tickets.len() > 1 => {
                    format!("the caches {}", key_title(key))
                }
                Kept::Caches(_) => "the caches".to_owned(),
            };
            notice(format!(
                "{which} were deleted during this session, so its copy is not kept"
            ));
        }
        Ok(())
    }
}

/// For the log
fn which(kept: Kept) -> String {
    match kept {
        Kept::ServiceData(data) => data.title.to_owned(),
        Kept::Caches(key) => format!("the caches {}", key_title(key)),
    }
}

/// How much of what Nix has built stays for each project
const MAX_BUILDS: u64 = 10_000_000_000;

/// What Nix has built in all sessions of a project
pub struct Builds {
    cache: hotdesk_builds::Builds,
    /// Without links, for a VM.
    pub folder: PathBuf,
    before: hotdesk_builds::State,
    _in_use: InUse,
}

fn builds_of(folders: &Folders) -> Owner {
    Owner::Service {
        project: folders.identity().to_owned(),
        name: hotdesk_nix::NAME.to_owned(),
    }
}

/// Where that is, whether it exists or not.
pub fn builds_folder(settings: &Settings, folders: &Folders) -> PathBuf {
    let builds = all(settings).builds(&builds_of(folders));
    builds.folder().to_owned()
}

impl Builds {
    /// Makes the folder ready for a session. Other sessions can prevent that, but this one is possible without it.
    pub fn open(settings: &Settings, folders: &Folders) -> Option<Self> {
        let open = || -> Result<Self> {
            let (cache, in_use) = all(settings).create_builds(&builds_of(folders))?;
            let before = cache.open()?;
            let folder = cache.folder().canonicalize()?;
            Ok(Self {
                cache,
                folder,
                before,
                _in_use: in_use,
            })
        };
        open()
            .inspect_err(|error| {
                notice(format!(
                    "this session cannot use or keep what Nix builds: {error:#}"
                ));
            })
            .ok()
    }

    /// Deletes what is too much, at the end of a session. This never makes one fail.
    pub fn shrink(&self, signals: &Signals) {
        // Most sessions do not build anything.
        if self.cache.state().is_ok_and(|state| state == self.before) {
            return;
        }
        if let Err(error) = self.cache.shrink(MAX_BUILDS, &|| signals.is_over()) {
            notice(format!("{error:#}"));
        }
    }
}

/// Deletes the caches of worktrees of this project that are gone. This is for the end of a session, so that no start
/// has to wait for it, and never makes one fail.
pub fn remove_old_worktrees(settings: &Settings, folders: &Folders) {
    let Some(repository) = folders.repository() else {
        return;
    };
    let caches = all(settings);
    let remove = || -> Result<()> {
        let mut gone = caches.worktrees(folders.identity())?;
        gone.retain(|owner| matches!(owner.missing(), Some(Missing::Worktree(_))));
        if gone.is_empty() {
            return Ok(());
        }
        let known = KnownWorktrees::of(repository)?;
        let start = Instant::now();
        for owner in gone {
            if matches!(owner.missing(), Some(Missing::Worktree(folder)) if !known.contains(folder))
            {
                caches.delete(|other| *other == owner)?;
            }
            if start.elapsed() > CLEANING {
                // The next session goes on.
                break;
            }
        }
        Ok(())
    };
    if let Err(error) = remove() {
        notice(format!(
            "cannot delete the caches of worktrees that no longer exist: {error:#}"
        ));
    }
}

/// The keys of all caches that several projects can share.
pub fn shared_keys(cache: &Path) -> Result<Vec<String>> {
    let saved = caches_in(cache).list()?.into_iter();
    let saved = saved.filter(|saved| saved.space.is_some());
    let keys = saved.filter_map(|saved| match saved.owner {
        Owner::Key(key) => Some(key),
        _ => None,
    });
    Ok(keys.collect())
}

/// The profiles that have caches of their own.
pub fn profiles(cache: &Path) -> Result<Vec<String>> {
    let saved = caches_in(cache).list()?.into_iter();
    let saved = saved.filter(|saved| saved.space.is_some());
    let names = saved.filter_map(|saved| match saved.owner {
        Owner::Profile(name) => Some(name),
        _ => None,
    });
    Ok(names.collect())
}

/// Whether other projects can use the caches with this key.
pub fn is_shared(key: &str) -> bool {
    matches!(key.parse(), Ok(Key::Profile | Key::Global | Key::Own(_)))
}

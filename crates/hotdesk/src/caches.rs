//! The caches of a session, and the commands to look after all that exist.

use std::{
    cell::RefCell,
    collections::BTreeMap,
    env,
    io::{Write, stdout},
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use anyhow::{Context, Error, Result, bail, ensure};
use hotdesk_cache::{Caches, Owner, Places, Saved, Ticket};
use hotdesk_config::{Cache, Config, Key, Kind, Section, Source};
use hotdesk_folders::{Folders, NOWHERE, real};
use hotdesk_notice::{notice, printable};
use hotdesk_repository::Repository;
use hotdesk_rules::{COPIED, HOME, Kept, Plan, Rule, key_title};
use hotdesk_session::Signals;
use hotdesk_vm::check_devices;
use unicode_normalization::UnicodeNormalization;

use crate::{
    cli::{CacheAction, SHELL},
    projects::{identity, is_gone, is_root},
    settings::Settings,
};

/// Nobody should have to wait for this at the end of a session. Even a large disk takes less.
const CLEANING: Duration = Duration::from_millis(500);

/// The same for reading which worktrees Git knows, because an agent can make this list as long as it wants.
const READING: Duration = Duration::from_millis(250);
const MAX_WORKTREES: usize = 1000;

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
        check_devices(plan.mounts.len(), disks)?;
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

fn caches_in(cache: &Path) -> Caches {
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
        let ticket = self
            .caches
            .open(&owner, disk, self.mke2fs)
            .context("cannot provide the caches")?;
        self.tickets.borrow_mut().insert(owner, ticket);
        Ok(())
    }

    pub fn keep(&self, kept: Kept, disk: &Path) -> Result<()> {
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

/// How much of what Nix has built stays for each project
const MAX_BUILDS: u64 = 10_000_000_000;

/// What Nix has built in all sessions of a project
pub struct Builds {
    cache: hotdesk_builds::Builds,
    /// Without links, for a VM.
    pub folder: PathBuf,
    before: hotdesk_builds::State,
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
            let cache = all(settings).create_builds(&builds_of(folders))?;
            let before = cache.open()?;
            let folder = cache.folder().canonicalize()?;
            Ok(Self {
                cache,
                folder,
                before,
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
        gone.retain(|owner| matches!(missing(owner), Some(Missing::Worktree(_))));
        if gone.is_empty() {
            return Ok(());
        }
        let known = KnownWorktrees::of(repository)?;
        let start = Instant::now();
        for owner in gone {
            if matches!(missing(&owner), Some(Missing::Worktree(folder)) if !known.contains(folder))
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

/// What the owner of a cache was, if it does not exist any more. That includes everything on a disk that is not
/// connected.
enum Missing<'a> {
    Project,
    Worktree(&'a Path),
}

fn missing(owner: &Owner) -> Option<Missing<'_>> {
    if owner.project().is_some_and(is_gone) {
        return Some(Missing::Project);
    }
    match owner {
        Owner::Worktree { folder, .. } if is_gone(folder) => Some(Missing::Worktree(folder)),
        _ => None,
    }
}

/// The worktrees that Git has not forgotten. An agent can change this list, so nothing but the caches of its own
/// project may depend on it.
struct KnownWorktrees(Vec<String>);

impl KnownWorktrees {
    fn of(repository: &Repository) -> Result<Self> {
        let start = Instant::now();
        let mut names = Vec::new();
        for (number, path) in repository.known_worktrees()?.enumerate() {
            // Without the rest, nobody can say what is missing in it.
            ensure!(
                number < MAX_WORKTREES && start.elapsed() < READING,
                "Git's list of worktrees is too long"
            );
            names.extend(path?.as_deref().map(Self::name));
        }
        Ok(Self(names))
    }

    fn contains(&self, folder: &Path) -> bool {
        self.0.contains(&Self::name(folder))
    }

    /// For a folder that is missing, nobody can say whether upper and lower case make a difference, or the two ways to
    /// write an accent. If in doubt, it is the same one, and its caches stay.
    fn name(path: &Path) -> String {
        let name: String = real(path).to_string_lossy().nfd().collect();
        name.to_lowercase().nfd().collect()
    }
}

/// Runs a command that shows or deletes caches. Without one, shows them.
pub fn command(action: Option<&CacheAction>, settings: &Settings) -> Result<()> {
    let caches = all(settings);
    match action {
        None | Some(CacheAction::List) => list(&caches),
        Some(CacheAction::Delete { key: Some(key), .. }) => delete_shared(
            &caches,
            &Owner::Key(key.clone()),
            &format!("with the key '{key}'"),
        ),
        Some(CacheAction::Delete {
            profile: Some(name),
            ..
        }) => delete_shared(
            &caches,
            &Owner::Profile(name.clone()),
            &format!("of the profile '{name}'"),
        ),
        Some(CacheAction::Delete { folder, .. }) => {
            delete(&caches, folder.as_deref(), &settings.home)
        }
        Some(CacheAction::Cleanup(how)) => cleanup(&caches, how.dry),
    }
}

fn list(caches: &Caches) -> Result<()> {
    let saved = caches.list()?;
    if saved.is_empty() {
        notice("there are no caches");
    }
    print(&saved)
}

fn print(saved: &[Saved]) -> Result<()> {
    let mut stdout = stdout();
    let mut lists = Lists::new();
    for Saved { owner, space } in saved {
        writeln!(
            stdout,
            "{:>8}  {}",
            size(*space),
            describe(owner, &mut lists)
        )?;
    }
    Ok(())
}

/// One line about an owner, and whether it still exists.
fn describe(owner: &Owner, lists: &mut Lists) -> String {
    let path = |path: &Path| printable(&path.display().to_string());
    let name = match owner {
        Owner::Key(key) => printable(key),
        Owner::Profile(name) if name == SHELL => {
            format!("{}  shells without a profile", Key::Profile)
        }
        Owner::Profile(name) => format!("{}  {}", Key::Profile, printable(name)),
        Owner::Project(project) => path(project),
        Owner::Worktree {
            project,
            folder,
            is_copied,
        } => {
            let copied = if *is_copied {
                ", copied to new ones"
            } else {
                ""
            };
            format!("{}  worktree {}{copied}", path(project), path(folder))
        }
        Owner::Service { project, name } if name == hotdesk_docker::NAME => {
            format!("{}  Docker images", path(project))
        }
        Owner::Service { project, name } if name == hotdesk_nix::NAME => {
            format!("{}  Nix builds", path(project))
        }
        Owner::Service { project, name } => {
            format!("{}  service {}", path(project), printable(name))
        }
    };
    let remark = match missing(owner) {
        None => return name,
        Some(Missing::Project) => "the project no longer exists",
        Some(Missing::Worktree(folder)) => match is_known(owner, folder, lists) {
            Some(false) => "the worktree no longer exists",
            Some(true) => "the worktree no longer exists, but Git still knows it",
            None => "the worktree no longer exists, but Git may still know it",
        },
    };
    format!("{name}  ({remark})")
}

/// Which worktrees Git knows, for each project. Nothing if that cannot be read.
type Lists = BTreeMap<PathBuf, Option<KnownWorktrees>>;

/// Whether Git still knows this worktree of a project that exists. Nothing if nobody can say.
fn is_known(owner: &Owner, folder: &Path, lists: &mut Lists) -> Option<bool> {
    let project = owner.project()?;
    let read = || match Repository::open(project)? {
        Some(repository) => KnownWorktrees::of(&repository),
        // The project does not use Git any more.
        None => Ok(KnownWorktrees(Vec::new())),
    };
    let list = lists
        .entry(project.to_owned())
        .or_insert_with(|| read().ok());
    list.as_ref().map(|known| known.contains(folder))
}

/// The keys of all caches that several projects can share.
pub fn shared_keys(cache: &Path) -> Result<Vec<String>> {
    let owners = caches_in(cache).list()?.into_iter();
    let keys = owners.filter_map(|saved| match saved.owner {
        Owner::Key(key) => Some(key),
        _ => None,
    });
    Ok(keys.collect())
}

/// The profiles that have caches of their own.
pub fn profiles(cache: &Path) -> Result<Vec<String>> {
    let owners = caches_in(cache).list()?.into_iter();
    let names = owners.filter_map(|saved| match saved.owner {
        Owner::Profile(name) => Some(name),
        _ => None,
    });
    Ok(names.collect())
}

/// Deletes the caches of the project that contains this folder, or the current one, with those of its worktrees.
fn delete(caches: &Caches, folder: Option<&Path>, home: &Path) -> Result<()> {
    let folder = match folder {
        Some(folder) => std::path::absolute(folder)?,
        None => env::current_dir().context("cannot use the current folder")?,
    };
    let folder = real(&folder);
    let delete = |project: &Path| caches.delete(|owner| owner.project() == Some(project));
    let is_worktree = |owner: &Owner| matches!(owner, Owner::Worktree { folder: worktree, .. } if *worktree == folder);
    // As the list shows it, also if the project does not exist any more
    let mut deleted = delete(&folder)?;
    // What is left of a removed worktree can be inside another project, which has nothing to do with this.
    let is_leftover = !is_root(&folder, home) && caches.contains(is_worktree)?;
    if deleted.is_empty() && folder.exists() && !is_leftover {
        deleted = delete(&identity(&folder, home)?)?;
    }
    if deleted.is_empty() {
        // Nothing leads from there to the project.
        deleted = caches.delete(is_worktree)?;
    }
    let what = match deleted.as_slice() {
        [] => bail!(
            "there are no caches for {}. 'hotdesk cache' lists those that exist",
            folder.display()
        ),
        all if all.iter().all(|saved| is_worktree(&saved.owner)) => {
            format!("the worktree {}", folder.display())
        }
        [first, ..] => {
            let project = first.owner.project().unwrap_or(&folder).display();
            let is_other = |saved: &Saved| matches!(saved.owner, Owner::Worktree { .. });
            if deleted.len() > 1 && deleted.iter().any(is_other) {
                format!("{project} and its worktrees")
            } else {
                project.to_string()
            }
        }
    };
    notice(format!(
        "deleted the caches of {what} ({})",
        size(space(&deleted))
    ));
    Ok(())
}

/// Deletes the caches of an owner that is no project. `which` says in a message who that is.
fn delete_shared(caches: &Caches, owner: &Owner, which: &str) -> Result<()> {
    let deleted = caches.delete(|other| other == owner)?;
    ensure!(
        !deleted.is_empty(),
        "there are no caches {which}. 'hotdesk cache' lists those that exist"
    );
    notice(format!(
        "deleted the caches {which} ({})",
        size(space(&deleted))
    ));
    Ok(())
}

/// Deletes the caches of projects and worktrees that are gone, or only shows them.
fn cleanup(caches: &Caches, is_dry: bool) -> Result<()> {
    let gone = gone(caches)?;
    if gone.is_empty() {
        notice("there are no caches of projects or worktrees that no longer exist");
        return Ok(());
    }
    print(&gone)?;
    if is_dry {
        notice("nothing was deleted. '--force' deletes these caches");
        return Ok(());
    }
    caches.delete(|owner| gone.iter().any(|saved| saved.owner == *owner))?;
    notice(format!(
        "these caches were deleted ({})",
        size(space(&gone))
    ));
    Ok(())
}

fn gone(caches: &Caches) -> Result<Vec<Saved>> {
    let mut saved = caches.list()?;
    saved.retain(|saved| missing(&saved.owner).is_some());
    Ok(saved)
}

/// The space that the command for cleaning up would free at most. Disks can share some of it.
pub fn space_of_gone(settings: &Settings) -> Result<u64> {
    Ok(space(&gone(&all(settings))?))
}

fn space(saved: &[Saved]) -> u64 {
    saved.iter().map(|saved| saved.space).sum()
}

/// Whether other projects can use the caches with this key.
pub fn is_shared(key: &str) -> bool {
    matches!(key.parse(), Ok(Key::Profile | Key::Global | Key::Own(_)))
}

/// As the Finder shows it
pub fn size(bytes: u64) -> String {
    let (unit, name) = match bytes {
        1_000_000_000.. => (1_000_000_000, "GB"),
        1_000_000.. => (1_000_000, "MB"),
        _ => (1000, "kB"),
    };
    let tenths = bytes / (unit / 10);
    format!("{}.{} {name}", tenths / 10, tenths % 10)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_are_short() {
        for (bytes, expected) in [
            (0, "0.0 kB"),
            (4096, "4.0 kB"),
            (999_999, "999.9 kB"),
            (1_250_000, "1.2 MB"),
            (12_345_678_901, "12.3 GB"),
        ] {
            assert_eq!(size(bytes), expected);
        }
    }
}

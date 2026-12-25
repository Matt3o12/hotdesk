//! The caches of a session, and the commands to look after all that exist.

use std::{
    cell::RefCell,
    collections::BTreeMap,
    env,
    io::{Write, stdout},
    path::Path,
};

use anyhow::{Context, Error, Result, bail, ensure};
use hotdesk_cache::{Caches, Owner, Places, Saved, Ticket};
use hotdesk_config::{Cache, Config, Key, Kind, Section, Source};
use hotdesk_folders::{Folders, NOWHERE, real};
use hotdesk_notice::{notice, printable};
use hotdesk_rules::{HOME, Plan, Rule};
use hotdesk_vm::check_devices;

use crate::{
    cli::CacheAction,
    projects::{identity, is_gone},
    settings::Settings,
};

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
            rule(name, cache, source, &|name, path| {
                let key = match cache.key {
                    // Then it is the same, and shares the disk with the others.
                    Key::Worktree if folders.repository().is_none() => &Key::Repo,
                    ref key => key,
                };
                hotdesk_cache::rule(name, path, &key.to_string(), &places)
            })
        })
        .collect::<Result<Vec<_>>>()?;
    // The session does this again with everything that it gets, but only after preparing a dev shell. Most
    // mistakes show here already.
    let plan = Plan::new([&folders.rules, others, &rules].concat())?;
    let keys = plan.cache_keys().len();
    if keys > 1 {
        check_devices(plan.mounts.len(), keys)?;
    }
    Ok(rules)
}

fn rule(
    name: &str,
    cache: &Cache,
    source: &Source,
    copy: &dyn Fn(&str, &str) -> Result<Rule>,
) -> Result<Rule> {
    let Cache { path, kind, .. } = cache;
    let rule = match kind {
        Kind::Copy => copy(name, path),
    };
    let rule = rule.with_context(|| format!("in the configuration in {source}"));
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
        rule(name, cache, source, &|name, path| {
            hotdesk_cache::rule_anywhere(name, path, &cache.key.to_string(), &places)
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

/// The disks with the caches for one session.
pub struct Disks<'a> {
    caches: Caches,
    folders: &'a Folders,
    mke2fs: &'a Path,
    /// By the key
    tickets: RefCell<BTreeMap<String, Ticket>>,
}

impl<'a> Disks<'a> {
    pub fn new(settings: &'a Settings, folders: &'a Folders) -> Self {
        Self {
            caches: all(settings),
            folders,
            mke2fs: &settings.mke2fs,
            tickets: RefCell::default(),
        }
    }

    /// `key` comes from [`rules`].
    pub fn open(&self, key: &str, disk: &Path) -> Result<()> {
        // An agent cannot make a project pass for another one.
        let project = self.folders.identity().to_owned();
        let owner = match key.parse().map_err(Error::msg)? {
            Key::Repo => Owner::Project(project),
            Key::Worktree => Owner::Worktree {
                project,
                folder: self.folders.project.clone(),
            },
            key @ (Key::Global | Key::Own(_)) => Owner::Key(key.to_string()),
        };
        let ticket = self
            .caches
            .open(&owner, disk, self.mke2fs)
            .context("cannot provide the caches")?;
        self.tickets.borrow_mut().insert(key.to_owned(), ticket);
        Ok(())
    }

    pub fn keep(&self, key: &str, disk: &Path) -> Result<()> {
        let tickets = self.tickets.borrow();
        if let Some(ticket) = tickets.get(key)
            && !self.caches.save(ticket, disk)?
        {
            let which = if tickets.len() > 1 {
                format!(" with the key '{key}'")
            } else {
                String::new()
            };
            notice(format!(
                "the caches{which} were deleted during this session, so its copy is not kept"
            ));
        }
        Ok(())
    }
}

/// What the owner of a cache was, if it does not exist any more. That includes everything on a disk that is not
/// connected.
enum Missing {
    Project,
    Worktree,
}

fn missing(owner: &Owner) -> Option<Missing> {
    if owner.project().is_some_and(is_gone) {
        return Some(Missing::Project);
    }
    match owner {
        Owner::Worktree { folder, .. } if is_gone(folder) => Some(Missing::Worktree),
        _ => None,
    }
}

/// Runs a command that shows or deletes caches. Without one, shows them.
pub fn command(action: Option<&CacheAction>, settings: &Settings) -> Result<()> {
    let caches = all(settings);
    match action {
        None | Some(CacheAction::List) => list(&caches),
        Some(CacheAction::Delete { key: Some(key), .. }) => delete_shared(&caches, key),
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
    for Saved { owner, space } in saved {
        writeln!(stdout, "{:>8}  {}", size(*space), describe(owner))?;
    }
    Ok(())
}

/// One line about an owner, and whether it still exists.
fn describe(owner: &Owner) -> String {
    let path = |path: &Path| printable(&path.display().to_string());
    let name = match owner {
        Owner::Key(key) => printable(key),
        Owner::Project(project) => path(project),
        Owner::Worktree { project, folder } => {
            format!("{}  worktree {}", path(project), path(folder))
        }
    };
    let remark = match missing(owner) {
        None => return name,
        Some(Missing::Project) => "the project no longer exists",
        Some(Missing::Worktree) => "the worktree no longer exists",
    };
    format!("{name}  ({remark})")
}

/// The keys of all caches that several projects can share.
pub fn shared_keys(cache: &Path) -> Result<Vec<String>> {
    let owners = caches_in(cache).list()?.into_iter();
    let keys = owners.filter_map(|saved| match saved.owner {
        Owner::Key(key) => Some(key),
        Owner::Project(_) | Owner::Worktree { .. } => None,
    });
    Ok(keys.collect())
}

/// Deletes the caches of the project that contains this folder, or the current one, with those of its worktrees.
fn delete(caches: &Caches, folder: Option<&Path>, home: &Path) -> Result<()> {
    let folder = match folder {
        Some(folder) => std::path::absolute(folder)?,
        None => env::current_dir().context("cannot use the current folder")?,
    };
    let folder = real(&folder);
    let delete = |project: &Path| caches.delete(|owner| owner.project() == Some(project));
    // As the list shows it, also if the project does not exist any more
    let mut deleted = delete(&folder)?;
    if deleted.is_empty() {
        deleted = if folder.exists() {
            delete(&identity(&folder, home)?)?
        } else {
            // Nothing leads from there to the project.
            let is_same = |owner: &Owner| matches!(owner, Owner::Worktree { folder: worktree, .. } if *worktree == folder);
            caches.delete(is_same)?
        };
    }
    let what = match deleted.as_slice() {
        [] => bail!(
            "there are no caches for {}. 'hotdesk cache' lists those that exist",
            folder.display()
        ),
        [
            Saved {
                owner: Owner::Worktree { folder, .. },
                ..
            },
        ] => format!("the worktree {}", folder.display()),
        [first, others @ ..] => {
            let project = first.owner.project().unwrap_or(&folder).display();
            if others.is_empty() {
                project.to_string()
            } else {
                format!("{project} and its worktrees")
            }
        }
    };
    notice(format!(
        "deleted the caches of {what} ({})",
        size(space(&deleted))
    ));
    Ok(())
}

fn delete_shared(caches: &Caches, key: &str) -> Result<()> {
    let deleted = caches.delete(|owner| matches!(owner, Owner::Key(other) if other == key))?;
    ensure!(
        !deleted.is_empty(),
        "there are no caches with the key '{key}'. 'hotdesk cache' lists those that exist"
    );
    notice(format!(
        "deleted the caches with the key '{key}' ({})",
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

fn space(saved: &[Saved]) -> u64 {
    saved.iter().map(|saved| saved.space).sum()
}

/// Whether other projects can use the caches with this key.
pub fn is_shared(key: &str) -> bool {
    matches!(key.parse(), Ok(Key::Global | Key::Own(_)))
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

//! The caches of the project, and the commands to look after those of all projects.

use std::{
    cell::RefCell,
    env,
    io::{Write, stdout},
    path::Path,
};

use anyhow::{Context, Result, bail};
use hotdesk_cache::{Caches, Places, Saved, Ticket};
use hotdesk_config::{Cache, Config, Kind, Section, Source};
use hotdesk_folders::{Folders, NOWHERE};
use hotdesk_notice::{notice, printable};
use hotdesk_rules::{HOME, Plan, Rule};

use crate::{projects::identity, settings::Settings};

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
                hotdesk_cache::rule(name, path, &places)
            })
        })
        .collect::<Result<Vec<_>>>()?;
    // The session does this again with everything that it gets, but only after preparing a dev shell. Most
    // mistakes show here already.
    Plan::new([&folders.rules, others, &rules].concat())?;
    Ok(rules)
}

fn rule(
    name: &str,
    cache: &Cache,
    source: &Source,
    copy: &dyn Fn(&str, &str) -> Result<Rule>,
) -> Result<Rule> {
    let Cache { path, kind } = cache;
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
            hotdesk_cache::rule_anywhere(name, path, &places)
        })
    });
    rules.collect()
}

fn all(settings: &Settings) -> Caches {
    Caches::new(settings.cache.join("caches"))
}

/// The disk with the caches for one session.
pub struct Disk<'a> {
    caches: Caches,
    /// All worktrees of a repository share it.
    project: &'a Path,
    mke2fs: &'a Path,
    ticket: RefCell<Option<Ticket>>,
}

impl<'a> Disk<'a> {
    pub fn new(settings: &'a Settings, folders: &'a Folders) -> Self {
        Self {
            caches: all(settings),
            project: folders.identity(),
            mke2fs: &settings.mke2fs,
            ticket: RefCell::default(),
        }
    }

    pub fn open(&self, disk: &Path) -> Result<()> {
        let ticket = self
            .caches
            .open(self.project, disk, self.mke2fs)
            .context("cannot provide the caches")?;
        self.ticket.replace(Some(ticket));
        Ok(())
    }

    pub fn keep(&self, disk: &Path) -> Result<()> {
        if let Some(ticket) = &*self.ticket.borrow()
            && !self.caches.save(ticket, disk)?
        {
            notice("the caches were deleted during this session, so its copy is not kept");
        }
        Ok(())
    }
}

/// Prints the projects that have caches.
pub fn list(settings: &Settings) -> Result<()> {
    let saved = all(settings).list()?;
    if saved.is_empty() {
        notice("there are no caches");
    }
    let mut stdout = stdout();
    for Saved { project, space } in saved {
        let project = printable(&project.display().to_string());
        writeln!(stdout, "{:>8}  {project}", size(space))?;
    }
    Ok(())
}

/// Deletes the caches of the project that contains this folder, or the current one.
pub fn delete(settings: &Settings, folder: Option<&Path>) -> Result<()> {
    let folder = match folder {
        Some(folder) => std::path::absolute(folder)?,
        None => env::current_dir().context("cannot use the current folder")?,
    };
    let folder = hotdesk_folders::real(&folder);
    let caches = all(settings);
    // As the list shows it, also if the project does not exist any more
    let mut deleted = caches.delete(&folder)?;
    if deleted.is_none() && folder.exists() {
        deleted = caches.delete(&identity(&folder, &settings.home)?)?;
    }
    let Some(Saved { project, space }) = deleted else {
        bail!(
            "there are no caches for {}. 'hotdesk cache' lists those that exist",
            folder.display()
        );
    };
    notice(format!(
        "deleted the caches of {} ({})",
        project.display(),
        size(space)
    ));
    Ok(())
}

/// As the Finder shows it
fn size(bytes: u64) -> String {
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

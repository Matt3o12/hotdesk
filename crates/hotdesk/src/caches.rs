//! The caches of the project, and the commands to look after those of all projects.

use std::{
    cell::RefCell,
    env,
    io::{Write, stdout},
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, bail};
use hotdesk_cache::{Caches, Places, Saved, Ticket};
use hotdesk_config::{Cache, Kind, Project};
use hotdesk_folders::Folders;
use hotdesk_notice::{notice, printable};
use hotdesk_repository::{Repository, project};
use hotdesk_rules::{Plan, Rule};

use crate::settings::{self, Settings};

/// The caches that the project's configuration lists. `state` is a folder that the VM can write to besides
/// those of the project. `others` are rules that the caches have to fit to.
pub fn rules(folders: &Folders, state: &Path, others: &[Rule]) -> Result<Vec<Rule>> {
    let Some(file) = settings::project_config()? else {
        return Ok(Vec::new());
    };
    folders
        .check_out_of_reach(&file, state)
        .with_context(|| format!("cannot use the configuration in {}", file.display()))?;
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
    let caches = Project::read(&file)?.caches;
    let rules = caches
        .iter()
        .map(|(name, Cache { path, kind })| match kind {
            Kind::Copy => hotdesk_cache::rule(name, path, &places),
        })
        .collect::<Result<Vec<_>>>()?;
    // The session does this again with everything that it gets, but only after preparing a dev shell. Most
    // mistakes show here already.
    Plan::new([&folders.rules, others, &rules].concat())?;
    Ok(rules)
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

/// The same as [`Folders::identity`], without looking at anything else.
fn identity(folder: &Path, home: &Path) -> Result<PathBuf> {
    let folder = project(folder, &hotdesk_folders::real(home));
    let repository = Repository::open(folder)?;
    Ok(repository
        .as_ref()
        .map_or(folder, Repository::main_worktree)
        .to_owned())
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

//! Who the caches and states belong to that hotdesk keeps on the host, for the commands to look after them.

use std::{
    collections::BTreeMap,
    env,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use anyhow::{Context, Result, ensure};
use hotdesk_config::Key;
use hotdesk_folders::{Folders, real};
use hotdesk_notice::printable;
use hotdesk_repository::Repository;
use hotdesk_stored::{Missing, Owner};
use unicode_normalization::UnicodeNormalization;

use crate::{
    cli::SHELL,
    projects::{identity, is_root},
};

/// Limits for reading which worktrees Git knows, because an agent can make this list as long as it wants.
const READING: Duration = Duration::from_millis(250);
const MAX_WORKTREES: usize = 1000;

/// Who shares caches or a state with this key. An agent cannot make a project pass for another one.
pub fn sharing(key: &Key, folders: &Folders, profile: &str) -> Owner {
    let project = folders.identity().to_owned();
    match key {
        Key::Worktree if folders.repository().is_some() => Owner::Worktree {
            project,
            folder: folders.project.clone(),
            is_copied: false,
        },
        // Without Git, there is only one worktree.
        Key::Worktree | Key::Repo => Owner::Project(project),
        Key::Profile => Owner::Profile(profile.to_owned()),
        Key::Global | Key::Own(_) => Owner::Key(key.to_string()),
    }
}

/// The folder that the user means, without links
pub fn folder_or_current(folder: Option<&Path>) -> Result<PathBuf> {
    let folder = match folder {
        Some(folder) => std::path::absolute(folder)?,
        None => env::current_dir().context("cannot use the current folder")?,
    };
    Ok(real(&folder))
}

pub fn is_worktree(owner: &Owner, folder: &Path) -> bool {
    matches!(owner, Owner::Worktree { folder: worktree, .. } if worktree == folder)
}

/// Which owners something is about
type Matches<'a> = &'a dyn Fn(&Owner) -> bool;

/// Takes what belongs to the project that contains this folder, with its worktrees. `contains` is whether there is any
/// such owner, and `take` returns what it has found.
pub fn of_folder<T>(
    folder: &Path,
    home: &Path,
    contains: &dyn Fn(Matches) -> Result<bool>,
    take: &dyn Fn(Matches) -> Result<Vec<T>>,
) -> Result<Vec<T>> {
    let of_project = |project: &Path| take(&|owner| owner.project() == Some(project));
    let is_worktree = |owner: &Owner| is_worktree(owner, folder);
    // As the list shows it, also if the project does not exist any more
    let mut found = of_project(folder)?;
    // What is left of a removed worktree can be inside another project, which has nothing to do with this.
    let is_leftover = !is_root(folder, home) && contains(&is_worktree)?;
    if found.is_empty() && folder.exists() && !is_leftover {
        found = of_project(&identity(folder, home)?)?;
    }
    if found.is_empty() {
        // Nothing leads from there to the project.
        found = take(&is_worktree)?;
    }
    Ok(found)
}

/// Where Git expects the linked worktrees of a repository, as it has written them. Fails if the list is too long, because
/// nobody could say then what is missing in it.
pub fn known_worktrees(repository: &Repository) -> Result<Vec<PathBuf>> {
    let start = Instant::now();
    let mut folders = Vec::new();
    for (number, path) in repository.known_worktrees()?.enumerate() {
        ensure!(
            number < MAX_WORKTREES && start.elapsed() < READING,
            "Git's list of worktrees is too long"
        );
        folders.extend(path?);
    }
    Ok(folders)
}

/// The worktrees that Git has not forgotten. An agent can change this list, so nothing but what hotdesk keeps for its
/// own project may depend on it.
pub struct KnownWorktrees(Vec<String>);

impl KnownWorktrees {
    pub fn of(repository: &Repository) -> Result<Self> {
        let folders = known_worktrees(repository)?;
        Ok(Self(folders.iter().map(|path| Self::name(path)).collect()))
    }

    pub fn contains(&self, folder: &Path) -> bool {
        self.0.contains(&Self::name(folder))
    }

    /// For a folder that is missing, nobody can say whether upper and lower case make a difference, or the two ways to
    /// write an accent. If in doubt, it is the same one, and what belongs to it stays.
    fn name(path: &Path) -> String {
        let name: String = real(path).to_string_lossy().nfd().collect();
        name.to_lowercase().nfd().collect()
    }
}

/// One line about the owner of a state, and whether it still exists.
pub fn describe(owner: &Owner, lists: &mut Lists) -> String {
    let path = |path: &Path| printable(&path.display().to_string());
    let name = match owner {
        Owner::Key(key) => printable(key),
        Owner::Profile(name) if name == SHELL => {
            format!("{}  shells without a profile", Key::Profile)
        }
        Owner::Profile(name) => format!("{}  {}", Key::Profile, printable(name)),
        Owner::Worktree {
            project, folder, ..
        } => format!("{}  worktree {}", path(project), path(folder)),
        // Nothing with a state is a service or an address.
        Owner::Project(project) | Owner::Service { project, .. } => path(project),
        Owner::Address(address) => printable(address),
    };
    let remark = match owner.missing() {
        None => return name,
        Some(Missing::Project) => "the project no longer exists".to_owned(),
        Some(Missing::Worktree(folder)) => {
            let known = known(owner, folder, lists);
            format!("the worktree no longer exists{known}")
        }
    };
    format!("{name}  ({remark})")
}

/// Which worktrees Git knows, for each project. Nothing if that cannot be read.
pub type Lists = BTreeMap<PathBuf, Option<KnownWorktrees>>;

/// What to add to the message that this worktree is missing. It can be on a disk that is not connected.
pub fn known(owner: &Owner, folder: &Path, lists: &mut Lists) -> &'static str {
    match is_known(owner, folder, lists) {
        Some(false) => "",
        Some(true) => ", but Git still knows it",
        None => ", but Git may still know it",
    }
}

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

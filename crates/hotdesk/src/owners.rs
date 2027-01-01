//! Who the caches and states belong to that hotdesk keeps on the host, for the commands to look after them.

use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use anyhow::{Result, ensure};
use hotdesk_config::Key;
use hotdesk_folders::{Folders, real};
use hotdesk_notice::printable;
use hotdesk_repository::Repository;
use hotdesk_stored::{Missing, Owner};
use unicode_normalization::UnicodeNormalization;

use crate::{
    agent_state,
    caches::caches_in,
    cli::SHELL,
    configuration::real_name,
    projects::{identity, is_root},
    settings::Settings,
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

/// The profile whose caches and states the user means with this word. What is stored can outlive its profile, and its name
/// can have become the alias of another one. The lists still show it with that name, so then it is not an alias. Looks at
/// caches and states, so that no command takes it for one while another does not.
pub fn stored_profile(word: &str, settings: &Settings) -> Result<String> {
    let name = real_name(word, &settings.home);
    if name == word {
        return Ok(name);
    }
    let is_it = |owner: &Owner| matches!(owner, Owner::Profile(other) if other == word);
    let mut caches = caches_in(&settings.cache).list()?.into_iter();
    let has_caches =
        caches.any(|saved| is_it(&saved.owner) && (saved.space.is_some() || saved.is_used));
    let mut states = agent_state::states(settings).places()?.into_iter();
    let is_stored = has_caches || states.any(|place| is_it(&place.owner));
    Ok(if is_stored { word.to_owned() } else { name })
}

pub fn is_worktree(owner: &Owner, folder: &Path) -> bool {
    matches!(owner, Owner::Worktree { folder: worktree, .. } if worktree == folder)
}

/// What of `all` belongs to the project that contains this folder, with its worktrees. `owner` says whose each of it is.
pub fn of_folder<T: Clone>(
    all: &[T],
    owner: fn(&T) -> &Owner,
    folder: &Path,
    home: &Path,
) -> Result<Vec<T>> {
    let take = |matches: &dyn Fn(&Owner) -> bool| -> Vec<T> {
        let found = all.iter().filter(|one| matches(owner(one)));
        found.cloned().collect()
    };
    let of_project = |project: &Path| take(&|owner| owner.project() == Some(project));
    let of_worktree = take(&|owner| is_worktree(owner, folder));
    // As the list shows it, also if the project does not exist any more
    let mut found = of_project(folder);
    // What is left of a removed worktree can be inside another project, which has nothing to do with this.
    let is_leftover = !is_root(folder, home) && !of_worktree.is_empty();
    if found.is_empty() && folder.exists() && !is_leftover {
        found = of_project(&identity(folder, home)?);
    }
    if found.is_empty() {
        // Nothing leads from there to the project.
        found = of_worktree;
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn a_folder_stands_for_its_project_or_for_what_is_left_of_a_worktree() {
        let home = tempfile::tempdir().unwrap();
        let home = home.path().canonicalize().unwrap();
        let path = |name: &str| home.join(name);
        fs::create_dir_all(path("other/.git")).unwrap();
        fs::write(path("other/.git/HEAD"), "ref: refs/heads/main\n").unwrap();
        fs::create_dir_all(path("other/.git/objects")).unwrap();
        fs::create_dir_all(path("other/.git/refs")).unwrap();
        fs::create_dir_all(path("other/left")).unwrap();
        fs::create_dir_all(path("other/src")).unwrap();
        let worktree = |folder: &str| Owner::Worktree {
            project: path("gone"),
            folder: path(folder),
            is_copied: false,
        };
        let gone = Owner::Project(path("gone"));
        let other = Owner::Project(path("other"));
        let (removed, left) = (worktree("removed"), worktree("other/left"));
        let key = Owner::Key(":global".to_owned());
        let all = [&key, &gone, &removed, &left, &other].map(Clone::clone);
        for (folder, expected) in [
            ("gone", vec![&gone, &removed, &left]),
            ("removed", vec![&removed]),
            // Whoever names it does not mean the project around it.
            ("other/left", vec![&left]),
            ("other", vec![&other]),
            ("other/src", vec![&other]),
            ("missing", vec![]),
        ] {
            let found = of_folder(&all, |owner| owner, &path(folder), &home).unwrap();
            assert_eq!(found.iter().collect::<Vec<_>>(), expected, "{folder}");
        }
    }

    #[test]
    fn if_in_doubt_git_still_knows_a_missing_worktree() {
        let known = KnownWorktrees(vec![KnownWorktrees::name(Path::new(
            "/missing/Gr\u{f6}\u{df}e",
        ))]);
        for (folder, is_known) in [
            ("/missing/Gr\u{f6}\u{df}e", true),
            ("/missing/gro\u{308}\u{df}E", true),
            ("/missing/Grosse", false),
            ("/missing", false),
        ] {
            assert_eq!(known.contains(Path::new(folder)), is_known, "{folder}");
        }
    }
}

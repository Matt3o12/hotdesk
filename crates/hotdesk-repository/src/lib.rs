//! Finds the folders that belong to a Git repository, without trusting its files.
//!
//! A repository can consist of several folders that refer to each other: linked worktrees, the
//! shared Git folder, submodules. An agent can write to these references. If hotdesk followed
//! them blindly, a session could make the next VM see any folder of the host.
//!
//! That is why a reference only counts if the other side refers back. A folder that no VM could
//! write to does not do that, unless it really belongs to the repository. For the same reason,
//! Git is not asked where a project is: it would believe `core.worktree`.

mod commit;
mod git;

use std::{
    cmp::Reverse,
    ffi::OsStr,
    fs::{self, ReadDir},
    io::ErrorKind,
    os::unix::ffi::OsStrExt,
    path::{Component, Path, PathBuf},
};

use anyhow::{Context, Result, bail, ensure};

pub use crate::commit::{Commit, Entry, Kind, Version};
pub use crate::git::{Answer, Git};

const DOT_GIT: &str = ".git";

/// Files with a reference contain one path.
const MAX_REFERENCE: u64 = 64 << 10;

/// The longest path that Linux accepts. macOS accepts less.
const MAX_PATH: usize = 4096;

/// A folder of the user together with its Git data. All paths are free of links.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Repository {
    /// The worktree, or the Git folder itself if it was opened directly.
    pub folder: PathBuf,
    /// What Git uses for this worktree.
    pub git_dir: PathBuf,
    /// What all worktrees share. The same as `git_dir` if this is not a linked worktree.
    pub common_dir: PathBuf,
}

/// The other worktrees of a repository.
#[derive(Debug, Default)]
pub struct Worktrees {
    /// The main one first, then those that were used last.
    pub folders: Vec<PathBuf>,
    pub aliases: Vec<Alias>,
}

/// A path that Git uses for a folder, although it is not the real one. On a host that ignores
/// upper and lower case, both lead to the folder. In a VM, only the real one does.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Alias {
    pub path: PathBuf,
    pub real: PathBuf,
}

/// A folder that has lost its connection to Git.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Lost {
    Worktree(PathBuf),
    Submodule(PathBuf),
}

/// The project that contains this folder: the closest parent with something called `.git`, or
/// the folder itself outside of Git.
///
/// Whether that `.git` works does not matter here. Otherwise, a broken one would make the
/// project larger.
///
/// Some people keep their home folder in Git. Its other folders are no part of that. Both paths must be
/// free of links.
pub fn project<'a>(folder: &'a Path, home: &Path) -> &'a Path {
    folder
        .ancestors()
        .find(|parent| fs::symlink_metadata(parent.join(DOT_GIT)).is_ok() || is_git_dir(parent))
        .filter(|project| !home.starts_with(project))
        .unwrap_or(folder)
}

impl Repository {
    /// The repository whose worktree is this folder. There is none if its Git folder does not
    /// exist, and Git does not work there on the host either.
    ///
    /// The result is only what the folder claims, see [`Repository::is_confirmed`].
    pub fn open(folder: &Path) -> Result<Option<Self>> {
        let dot_git = folder.join(DOT_GIT);
        let git_dir = match fs::symlink_metadata(&dot_git) {
            Ok(metadata) if metadata.is_file() => match git_file(&dot_git)? {
                Some(path) => path,
                None => return Ok(None),
            },
            Ok(_) => dot_git,
            Err(_) if is_git_dir(folder) => folder.to_owned(),
            Err(_) => return Ok(None),
        };
        let Ok(git_dir) = fs::canonicalize(git_dir) else {
            return Ok(None);
        };
        let common_dir = match reference(&git_dir.join("commondir"), "")? {
            Some(path) => match fs::canonicalize(path) {
                Ok(path) => path,
                Err(_) => return Ok(None),
            },
            None => git_dir.clone(),
        };
        Ok(Some(Self {
            folder: folder.to_owned(),
            git_dir,
            common_dir,
        }))
    }

    /// Whether everything that Git needs is in the folder itself.
    pub fn is_self_contained(&self) -> bool {
        self.git_dir.starts_with(&self.folder) && self.common_dir.starts_with(&self.folder)
    }

    /// Whether the Git folder refers back to this worktree.
    pub fn is_confirmed(&self, git: &Git) -> Result<bool> {
        if self.is_self_contained() {
            return Ok(true);
        }
        if self.git_dir != self.common_dir {
            return self.is_linked();
        }
        // The Git folder of a submodule
        let worktree = git
            .config_of(&self.git_dir, &["--get", "core.worktree"])?
            .value()?;
        Ok(worktree.is_some_and(|path| {
            fs::canonicalize(self.git_dir.join(OsStr::from_bytes(&path)))
                .is_ok_and(|path| path == self.folder)
        }))
    }

    /// Whether this is a linked worktree, and the shared Git folder refers back to it.
    ///
    /// A project in a folder that is called `worktrees` can pass for its own entry. Then, all that refers back is in the
    /// project, and the shared folder would be whatever is around `worktrees`. So that one has to be a Git folder itself.
    fn is_linked(&self) -> Result<bool> {
        Ok(is_git_dir(&self.common_dir)
            && is_entry(&self.git_dir, &self.common_dir)
            && linked_worktree(&self.git_dir)?.is_some_and(|(folder, _)| folder == self.folder))
    }

    /// Stands for all worktrees of a repository: the main one, or the shared Git folder if that is not
    /// called `.git`. This is the folder itself if it is no linked worktree, or if only the folder says so.
    /// Otherwise, an agent could make a project pass for another one.
    ///
    /// Whatever hotdesk keeps for a project belongs to this folder, and not to a single worktree.
    pub fn main_worktree(&self) -> &Path {
        if !self.is_linked().unwrap_or(false) {
            return &self.folder;
        }
        match self.common_dir.parent() {
            Some(parent) if self.common_dir.ends_with(DOT_GIT) => parent,
            _ => &self.common_dir,
        }
    }

    /// How this worktree and its Git folder refer to each other, if they use other paths than the
    /// real ones.
    pub fn aliases(&self) -> Vec<Alias> {
        let mut aliases = Vec::new();
        // Whatever cannot be read here has no path that Git could use.
        if let Ok(Some(path)) = git_file(&self.folder.join(DOT_GIT)) {
            aliases.extend(alias(&path, &self.git_dir));
        }
        if self.git_dir != self.common_dir
            && let Ok(Some((folder, path))) = linked_worktree(&self.git_dir)
        {
            aliases.extend(alias(&path, &folder));
        }
        aliases
    }

    /// All other worktrees that exist. Only folders that refer to this repository themselves count.
    pub fn other_worktrees(&self, git: &Git) -> Result<Worktrees> {
        let mut linked = Vec::new();
        let mut aliases = Vec::new();
        for entry in self.entries()? {
            // A damaged entry does not belong to a worktree that could be mounted.
            if let Ok(Some((folder, path))) = linked_worktree(&entry) {
                let used = fs::metadata(&entry)?.modified()?;
                aliases.extend(alias(&path, &folder));
                linked.push((Reverse(used), folder));
            }
        }
        linked.sort();

        let mut worktrees = Vec::new();
        if let Some(main) = self.common_dir.parent()
            && self.common_dir.ends_with(DOT_GIT)
            && main != self.folder
            && !self.is_bare(git)?
        {
            worktrees.push(main.to_owned());
        }
        worktrees.extend(linked.into_iter().map(|(_, folder)| folder));
        worktrees.retain(|folder| *folder != self.folder);
        Ok(Worktrees {
            folders: worktrees,
            aliases,
        })
    }

    /// Where Git expects its linked worktrees, also those that are missing. The paths are as Git has written them. One
    /// that cannot be read is an error, because nobody knows what it was about.
    ///
    /// An agent can change this list and make it very long. That is why it is read step by step, and what turns out to be
    /// no worktree is a step too.
    pub fn known_worktrees(&self) -> Result<impl Iterator<Item = Result<Option<PathBuf>>>> {
        // Without it, nothing can be said about them.
        fs::read_dir(&self.common_dir)
            .with_context(|| format!("cannot read {}", self.common_dir.display()))?;
        let entries = self.read_entries()?.into_iter().flatten();
        Ok(entries.map(|entry| {
            let entry = entry?.path();
            if !is_entry(&entry, &self.common_dir) {
                return Ok(None);
            }
            let dot_git = reference(&entry.join("gitdir"), "")?;
            let folder = dot_git.as_deref().and_then(Path::parent);
            ensure!(
                folder.is_none_or(|folder| folder.as_os_str().len() < MAX_PATH),
                "the path in {} is too long",
                entry.display()
            );
            Ok(folder.map(Path::to_owned))
        }))
    }

    /// The worktree or submodule that contains this folder, if it is inside this worktree but its
    /// `.git` is missing. Git would take the folder for a part of this worktree.
    ///
    /// This finds accidents. An agent can hide them.
    pub fn lost(&self, folder: &Path, git: &Git) -> Result<Option<Lost>> {
        let is_between = |path: &Path| {
            path != self.folder && path.starts_with(&self.folder) && folder.starts_with(path)
        };
        if folder == self.folder {
            return Ok(None);
        }
        for entry in self.entries()? {
            if let Ok(Some(dot_git)) = reference(&entry.join("gitdir"), "")
                && let Some(Ok(path)) = dot_git.parent().map(fs::canonicalize)
                && is_between(&path)
            {
                return Ok(Some(Lost::Worktree(path)));
            }
        }
        let modules = self.folder.join(".gitmodules");
        // Reading something else could take forever.
        if fs::symlink_metadata(&modules).is_ok_and(|metadata| metadata.is_file()) {
            let paths = git
                .config_file(&modules, &["--get-regexp", r"^submodule\..*\.path$"])?
                .values()
                .unwrap_or_default();
            for entry in paths {
                // A key, which has no line breaks, and the path
                let path = entry
                    .splitn(2, |byte| *byte == b'\n')
                    .nth(1)
                    .unwrap_or_default();
                let path = self.folder.join(OsStr::from_bytes(path));
                if is_between(&path) {
                    return Ok(Some(Lost::Submodule(path)));
                }
            }
        }
        Ok(None)
    }

    /// The folders of all linked worktrees in the shared Git folder.
    fn entries(&self) -> Result<Vec<PathBuf>> {
        let mut found = Vec::new();
        for entry in self.read_entries()?.into_iter().flatten() {
            let entry = entry?.path();
            if is_entry(&entry, &self.common_dir) {
                found.push(entry);
            }
        }
        Ok(found)
    }

    /// Everything that is next to them, too. Nothing if there never was a linked worktree.
    fn read_entries(&self) -> Result<Option<ReadDir>> {
        let folder = self.common_dir.join("worktrees");
        match fs::read_dir(&folder) {
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
            entries => entries
                .map(Some)
                .with_context(|| format!("cannot read {}", folder.display())),
        }
    }

    fn is_bare(&self, git: &Git) -> Result<bool> {
        let value = git
            .config_of(&self.common_dir, &["--type=bool", "--get", "core.bare"])?
            .value()?;
        Ok(value.as_deref() == Some(b"true"))
    }
}

/// Whether this is the folder for a linked worktree in a shared Git folder, and not a link to
/// somewhere else.
fn is_entry(path: &Path, common_dir: &Path) -> bool {
    path.parent() == Some(&common_dir.join("worktrees"))
        && fs::canonicalize(path).is_ok_and(|real| real == path)
}

/// The other path that Git uses, if it is not the real one but leads there.
fn alias(path: &Path, real: &Path) -> Option<Alias> {
    // Relative references go through parents.
    let mut plain = PathBuf::new();
    for part in path.components() {
        if part == Component::ParentDir {
            plain.pop();
        } else {
            plain.push(part);
        }
    }
    let leads_there = plain != real && fs::canonicalize(&plain).is_ok_and(|path| path == real);
    leads_there.then(|| Alias {
        path: plain,
        real: real.to_owned(),
    })
}

/// The worktree that belongs to this folder in `worktrees`, if both refer to each other: its real
/// path, and the one that Git has written down.
fn linked_worktree(entry: &Path) -> Result<Option<(PathBuf, PathBuf)>> {
    let Some(dot_git) = reference(&entry.join("gitdir"), "")? else {
        return Ok(None);
    };
    let Some(folder) = dot_git
        .parent()
        .filter(|_| dot_git.ends_with(DOT_GIT))
        .and_then(|folder| fs::canonicalize(folder).ok())
    else {
        return Ok(None);
    };
    let back = git_file(&folder.join(DOT_GIT))
        // Whatever this is, it is no worktree.
        .unwrap_or_default()
        .and_then(|path| fs::canonicalize(path).ok());
    let written = dot_git.parent().unwrap_or(&dot_git).to_owned();
    Ok((back.as_deref() == Some(entry)).then_some((folder, written)))
}

/// What the file `.git` in a worktree refers to.
fn git_file(path: &Path) -> Result<Option<PathBuf>> {
    reference(path, "gitdir: ")
}

/// Reads a path from a file. A relative one starts at the file's folder.
fn reference(path: &Path, prefix: &str) -> Result<Option<PathBuf>> {
    let metadata = match fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error).with_context(|| format!("cannot read {}", path.display())),
    };
    // Reading something else could take forever.
    if !metadata.is_file() || metadata.len() > MAX_REFERENCE {
        bail!("{} is not a file that Git has written", path.display());
    }
    let content = fs::read(path).with_context(|| format!("cannot read {}", path.display()))?;
    let Some(target) = content.strip_prefix(prefix.as_bytes()) else {
        bail!("{} is not a file that Git has written", path.display());
    };
    let end = target
        .iter()
        .rposition(|byte| !matches!(byte, b'\n' | b'\r'))
        .map_or(0, |last| last + 1);
    let target = OsStr::from_bytes(target.get(..end).unwrap_or_default());
    Ok(path.parent().map(|folder| folder.join(target)))
}

/// Whether Git would accept this folder itself as a repository.
fn is_git_dir(folder: &Path) -> bool {
    fs::symlink_metadata(folder.join("HEAD")).is_ok()
        && folder.join("objects").is_dir()
        && folder.join("refs").is_dir()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;
    use tempfile::TempDir;

    /// Builds what Git would create, because the tests also run where there is no Git.
    struct Host {
        _folder: TempDir,
        root: PathBuf,
    }

    impl Host {
        fn new() -> Self {
            let folder = tempfile::tempdir().unwrap();
            let root = fs::canonicalize(folder.path()).unwrap();
            Self {
                _folder: folder,
                root,
            }
        }

        fn path(&self, path: &str) -> PathBuf {
            self.root.join(path)
        }

        fn write(&self, path: &str, content: &str) {
            let path = self.path(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, content).unwrap();
        }

        fn git_dir(&self, path: &str) {
            self.write(&format!("{path}/HEAD"), "ref: refs/heads/main\n");
            fs::create_dir_all(self.path(path).join("objects")).unwrap();
            fs::create_dir_all(self.path(path).join("refs")).unwrap();
        }

        fn worktree(&self, common: &str, name: &str, folder: &str) {
            let entry = format!("{common}/worktrees/{name}");
            let root = self.root.display();
            self.write(
                &format!("{entry}/gitdir"),
                &format!("{root}/{folder}/.git\n"),
            );
            self.write(&format!("{entry}/commondir"), "../..\n");
            self.write(
                &format!("{folder}/.git"),
                &format!("gitdir: {root}/{entry}\n"),
            );
        }

        fn open(&self, folder: &str) -> Option<Repository> {
            Repository::open(&self.path(folder)).unwrap()
        }

        fn is_confirmed(&self, folder: &str) -> bool {
            self.open(folder).unwrap().is_confirmed(&no_git()).unwrap()
        }

        fn main_worktree(&self, folder: &str) -> PathBuf {
            self.open(folder).unwrap().main_worktree().to_owned()
        }

        fn others(&self, folder: &str) -> Vec<PathBuf> {
            let repository = self.open(folder).unwrap();
            let mut others = repository.other_worktrees(&no_git()).unwrap().folders;
            others.sort();
            others
        }
    }

    /// Finds no setting.
    fn no_git() -> Git {
        Git::new("false".into())
    }

    #[test]
    fn worktrees_find_each_other() {
        let host = Host::new();
        host.git_dir("main/.git");
        host.worktree("main/.git", "a", "a");
        host.worktree("main/.git", "b", "main/nested/b");
        host.worktree("main/.git", "gone", "gone");
        fs::remove_dir_all(host.path("gone")).unwrap();

        let a = host.open("a").unwrap();
        assert_eq!(a.git_dir, host.path("main/.git/worktrees/a"));
        assert_eq!(a.common_dir, host.path("main/.git"));
        assert!(a.is_confirmed(&no_git()).unwrap());
        assert!(!a.is_self_contained());
        assert_eq!(
            host.others("a"),
            ["main", "main/nested/b"].map(|p| host.path(p))
        );
        assert_eq!(
            host.others("main"),
            ["a", "main/nested/b"].map(|p| host.path(p))
        );
        assert!(host.open("main").unwrap().is_self_contained());
        for folder in ["main", "a", "main/nested/b"] {
            assert_eq!(host.main_worktree(folder), host.path("main"), "{folder}");
        }
    }

    #[test]
    fn git_still_knows_missing_worktrees() {
        let host = Host::new();
        host.git_dir("main/.git");
        let known = || {
            let main = host.open("main").unwrap();
            let known = main.known_worktrees().unwrap();
            known.collect::<Result<Vec<_>>>().map(|known| {
                let mut known: Vec<_> = known.into_iter().flatten().collect();
                known.sort();
                known
            })
        };
        assert_eq!(known().unwrap(), [] as [PathBuf; 0]);
        host.worktree("main/.git", "a", "a");
        host.worktree("main/.git", "gone", "gone");
        fs::remove_dir_all(host.path("gone")).unwrap();
        assert_eq!(known().unwrap(), ["a", "gone"].map(|p| host.path(p)));

        // Nobody knows what this one was about.
        for length in [100_000, 5000] {
            host.write("main/.git/worktrees/gone/gitdir", &"a/".repeat(length / 2));
            assert!(known().is_err());
        }
        let main = host.open("main").unwrap();
        fs::remove_dir_all(host.path("main/.git/worktrees")).unwrap();
        assert_eq!(known().unwrap(), [] as [PathBuf; 0]);
        fs::remove_dir_all(host.path("main")).unwrap();
        assert!(main.known_worktrees().is_err());
    }

    #[test]
    fn relative_references_work() {
        let host = Host::new();
        host.git_dir("main/.git");
        host.worktree("main/.git", "a", "a");
        host.write("a/.git", "gitdir: ../main/.git/worktrees/a\n");
        host.write("main/.git/worktrees/a/gitdir", "../../../../a/.git\n");
        assert!(host.is_confirmed("a"));
        assert_eq!(host.others("main"), [host.path("a")]);
    }

    #[test]
    fn other_paths_to_a_folder_are_known() {
        let host = Host::new();
        host.git_dir("main/.git");
        host.worktree("main/.git", "a", "a");
        assert_eq!(host.open("a").unwrap().aliases(), []);

        // Works on every system, while other cases only lead to the same folder on some.
        symlink(&host.root, host.path("link")).unwrap();
        let entry = "main/.git/worktrees/a";
        host.write(&format!("{entry}/gitdir"), "../../../../link/a/.git");
        let written = format!("gitdir: {}", host.path("link").join(entry).display());
        host.write("a/.git", &written);
        let folder = Alias {
            path: host.path("link/a"),
            real: host.path("a"),
        };
        let git_dir = Alias {
            path: host.path("link").join(entry),
            real: host.path(entry),
        };
        let a = host.open("a").unwrap();
        assert_eq!(a.aliases(), [git_dir, folder.clone()]);
        let main = host.open("main").unwrap();
        assert_eq!(main.other_worktrees(&no_git()).unwrap().aliases, [folder]);
    }

    #[test]
    fn a_worktree_without_its_git_file_is_noticed() {
        let host = Host::new();
        host.git_dir("main/.git");
        host.worktree("main/.git", "a", "main/a");
        fs::create_dir_all(host.path("main/a/sub")).unwrap();
        fs::create_dir_all(host.path("main/b")).unwrap();
        fs::remove_file(host.path("main/a/.git")).unwrap();
        let main = host.open("main").unwrap();
        let lost = |folder: &str| main.lost(&host.path(folder), &no_git()).unwrap();
        assert_eq!(
            lost("main/a/sub"),
            Some(Lost::Worktree(host.path("main/a")))
        );
        assert_eq!(lost("main/a"), Some(Lost::Worktree(host.path("main/a"))));
        assert_eq!(lost("main/b"), None);
        assert_eq!(lost("main"), None);
    }

    #[test]
    fn a_project_cannot_claim_an_unrelated_repository() {
        let host = Host::new();
        host.git_dir("other/.git");
        host.worktree("other/.git", "tree", "other-tree");
        let root = host.root.display().to_string();

        let assert_refused = || {
            assert!(!host.is_confirmed("a"));
            // Even if the user allows to use the Git folder, it remains a project of its own.
            assert_eq!(host.main_worktree("a"), host.path("a"));
        };
        host.write("a/.git", &format!("gitdir: {root}/other/.git\n"));
        assert_refused();
        host.write(
            "a/.git",
            &format!("gitdir: {root}/other/.git/worktrees/tree\n"),
        );
        assert_refused();
        // A Git folder in the project that refers back, but shares the data of the other one
        host.write("a/fake/gitdir", &format!("{root}/a/.git\n"));
        host.write("a/fake/commondir", &format!("{root}/other/.git\n"));
        host.write("a/.git", &format!("gitdir: {root}/a/fake\n"));
        assert_refused();
        // The same with a link
        fs::remove_file(host.path("a/.git")).unwrap();
        symlink(host.path("other/.git"), host.path("a/.git")).unwrap();
        assert_refused();
    }

    #[test]
    fn a_project_in_a_folder_called_worktrees_cannot_claim_what_is_around_it() {
        let host = Host::new();
        host.write("code/secret", "");
        // It passes for its own entry in a Git folder.
        let project = "code/worktrees/a";
        host.write(&format!("{project}/.git"), "gitdir: .\n");
        host.write(&format!("{project}/gitdir"), ".git\n");
        host.write(&format!("{project}/commondir"), "../..\n");
        assert_eq!(host.open(project).unwrap().common_dir, host.path("code"));
        assert!(!host.is_confirmed(project));
        assert_eq!(host.main_worktree(project), host.path(project));
    }

    #[test]
    fn a_project_does_not_pass_for_a_repository_inside_it() {
        let host = Host::new();
        host.git_dir("a/.git");
        host.git_dir("a/sub/.git");
        host.write("a/.git/commondir", "../sub/.git");
        assert!(host.open("a").unwrap().is_self_contained());
        assert_eq!(host.main_worktree("a"), host.path("a"));
    }

    #[test]
    fn a_submodule_is_no_worktree_of_the_repository_around_it() {
        let host = Host::new();
        host.git_dir("main/.git");
        host.git_dir("main/.git/modules/sub");
        host.write("main/sub/.git", "gitdir: ../.git/modules/sub\n");
        assert_eq!(host.main_worktree("main/sub"), host.path("main/sub"));
    }

    #[test]
    fn a_repository_cannot_claim_unrelated_folders() {
        let host = Host::new();
        let root = host.root.display().to_string();
        host.git_dir("main/.git");
        host.git_dir("other/.git");
        host.worktree("other/.git", "tree", "other-tree");
        host.write("documents/file", "");

        for (name, folder) in [("1", "documents"), ("2", "other"), ("3", "other-tree")] {
            let entry = format!("main/.git/worktrees/{name}");
            host.write(&format!("{entry}/gitdir"), &format!("{root}/{folder}/.git"));
        }
        host.write(
            "main/.git/worktrees/4/gitdir",
            &format!("{root}/documents/file"),
        );
        // The entry of the other repository refers to its worktree, and back.
        let link = host.path("main/.git/worktrees/tree");
        symlink(host.path("other/.git/worktrees/tree"), link).unwrap();
        assert_eq!(host.others("main"), [] as [PathBuf; 0]);

        fs::remove_dir_all(host.path("main/.git/worktrees")).unwrap();
        let link = host.path("main/.git/worktrees");
        symlink(host.path("other/.git/worktrees"), link).unwrap();
        assert_eq!(host.others("main"), [] as [PathBuf; 0]);
    }

    #[test]
    fn strange_files_are_errors_and_do_not_block() {
        let host = Host::new();
        host.write("a/.git", "something else");
        assert!(Repository::open(&host.path("a")).is_err());
        host.write("b/.git", &format!("gitdir: {}", "x".repeat(100_000)));
        assert!(Repository::open(&host.path("b")).is_err());
        host.git_dir("main/.git");
        fs::create_dir_all(host.path("main/.git/worktrees/x/gitdir")).unwrap();
        assert_eq!(host.others("main"), [] as [PathBuf; 0]);
    }

    #[test]
    fn a_missing_git_folder_is_no_repository() {
        let host = Host::new();
        host.write("a/.git", "gitdir: /does/not/exist\n");
        fs::create_dir(host.path("b")).unwrap();
        assert_eq!(host.open("a"), None);
        assert_eq!(host.open("b"), None);
    }

    #[test]
    fn the_project_is_the_closest_worktree() {
        let host = Host::new();
        host.git_dir("main/.git");
        host.worktree("main/.git", "a", "main/a");
        fs::create_dir_all(host.path("main/a/sub")).unwrap();
        fs::create_dir_all(host.path("main/sub")).unwrap();
        host.git_dir("bare");
        let home = host.path("home");
        for (folder, expected) in [
            ("main/sub", "main"),
            ("main/a/sub", "main/a"),
            ("main/.git/refs", "main/.git"),
            ("bare/refs", "bare"),
            // Outside of Git
            ("", ""),
        ] {
            let folder = host.path(folder);
            assert_eq!(project(&folder, &home), host.path(expected));
        }
        // A broken one does not make the project larger.
        host.write("main/a/.git", "");
        let folder = host.path("main/a/sub");
        assert_eq!(project(&folder, &home), host.path("main/a"));
        // Unless it contains the whole home folder
        for home in ["main/a", "main/a/home"] {
            assert_eq!(project(&folder, &host.path(home)), folder);
        }
    }

    #[test]
    fn a_bare_repository_has_worktrees_but_no_main_one() {
        let host = Host::new();
        host.git_dir("project/.bare");
        host.worktree("project/.bare", "a", "project/a");
        host.worktree("project/.bare", "b", "project/b");
        assert_eq!(host.others("project/a"), [host.path("project/b")]);
        assert_eq!(host.others("project/.bare").len(), 2);
        // So the Git folder stands for them.
        for folder in ["project/a", "project/b", "project/.bare"] {
            assert_eq!(host.main_worktree(folder), host.path("project/.bare"));
        }
    }
}

//! Finds the folders that belong to a Git repository, without trusting its files.
//!
//! A repository can consist of several folders that refer to each other: linked worktrees, the
//! shared Git folder, submodules. An agent can write to these references. If hotdesk followed
//! them blindly, a session could make the next VM see any folder of the host.
//!
//! That is why a reference only counts if the other side refers back. A folder that no VM could
//! write to does not do that, unless it really belongs to the repository. For the same reason,
//! Git is not asked where a project is: it would believe `core.worktree`.

mod git;

use std::{
    cmp::Reverse,
    ffi::OsStr,
    fs,
    io::ErrorKind,
    os::unix::ffi::OsStrExt,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, bail};

pub use crate::git::{Answer, Git};

const DOT_GIT: &str = ".git";

/// Files with a reference contain one path.
const MAX_REFERENCE: u64 = 64 << 10;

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

/// The project that contains this folder: the closest parent with something called `.git`, or
/// the folder itself outside of Git.
///
/// Whether that `.git` works does not matter here. Otherwise, a broken one would make the
/// project larger.
pub fn project(folder: &Path) -> &Path {
    folder
        .ancestors()
        .find(|parent| fs::symlink_metadata(parent.join(DOT_GIT)).is_ok() || is_git_dir(parent))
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
            return Ok(is_entry(&self.git_dir, &self.common_dir)
                && linked_worktree(&self.git_dir)?.as_ref() == Some(&self.folder));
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

    /// All other worktrees that exist: the main one first, then those that were used last. Only
    /// folders that refer to this repository themselves count.
    pub fn other_worktrees(&self, git: &Git) -> Result<Vec<PathBuf>> {
        let mut linked = Vec::new();
        let entries = self.common_dir.join("worktrees");
        match fs::read_dir(&entries) {
            Ok(entries) => {
                for entry in entries {
                    let entry = entry?.path();
                    if !is_entry(&entry, &self.common_dir) {
                        continue;
                    }
                    // A damaged entry does not belong to a worktree that could be mounted.
                    if let Ok(Some(folder)) = linked_worktree(&entry) {
                        let used = fs::metadata(&entry)?.modified()?;
                        linked.push((Reverse(used), folder));
                    }
                }
            }
            Err(error) if error.kind() == ErrorKind::NotFound => {}
            Err(error) => {
                return Err(error).with_context(|| format!("cannot read {}", entries.display()));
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
        Ok(worktrees)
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

/// The worktree that belongs to this folder in `worktrees`, if both refer to each other.
fn linked_worktree(entry: &Path) -> Result<Option<PathBuf>> {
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
    Ok((back.as_deref() == Some(entry)).then_some(folder))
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

        fn others(&self, folder: &str) -> Vec<PathBuf> {
            let repository = self.open(folder).unwrap();
            let mut others = repository.other_worktrees(&no_git()).unwrap();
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
    fn a_project_cannot_claim_an_unrelated_repository() {
        let host = Host::new();
        host.git_dir("other/.git");
        host.worktree("other/.git", "tree", "other-tree");
        let root = host.root.display().to_string();

        host.write("a/.git", &format!("gitdir: {root}/other/.git\n"));
        assert!(!host.is_confirmed("a"));
        host.write(
            "a/.git",
            &format!("gitdir: {root}/other/.git/worktrees/tree\n"),
        );
        assert!(!host.is_confirmed("a"));
        // A Git folder in the project that refers back, but shares the data of the other one
        host.write("a/fake/gitdir", &format!("{root}/a/.git\n"));
        host.write("a/fake/commondir", &format!("{root}/other/.git\n"));
        host.write("a/.git", &format!("gitdir: {root}/a/fake\n"));
        assert!(!host.is_confirmed("a"));
        // The same with a link
        fs::remove_file(host.path("a/.git")).unwrap();
        symlink(host.path("other/.git"), host.path("a/.git")).unwrap();
        assert!(!host.is_confirmed("a"));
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
        for (folder, expected) in [
            ("main/sub", "main"),
            ("main/a/sub", "main/a"),
            ("main/.git/refs", "main/.git"),
            ("bare/refs", "bare"),
            // Outside of Git
            ("", ""),
        ] {
            assert_eq!(project(&host.path(folder)), host.path(expected), "{folder}");
        }
        // A broken one does not make the project larger.
        host.write("main/a/.git", "");
        assert_eq!(project(&host.path("main/a/sub")), host.path("main/a"));
    }

    #[test]
    fn a_bare_repository_has_worktrees_but_no_main_one() {
        let host = Host::new();
        host.git_dir("project/.bare");
        host.worktree("project/.bare", "a", "project/a");
        host.worktree("project/.bare", "b", "project/b");
        assert_eq!(host.others("project/a"), [host.path("project/b")]);
        assert_eq!(host.others("project/.bare").len(), 2);
    }
}

//! The files that a flake consists of.

use std::{
    borrow::Cow,
    collections::{BTreeMap, BTreeSet, HashSet},
    ffi::{OsStr, OsString},
    io::{self, Read},
    os::unix::ffi::{OsStrExt, OsStringExt},
    path::{Component, Path, PathBuf},
};

use anyhow::{Context, Result, ensure};
use hotdesk_repository::{Commit, Entry, Kind};
use sha2::{Digest, Sha256, digest::Output};

use crate::folder::{Item, Tree, is_executable};

const LOCK: &str = "flake.lock";

/// Outside of Git, more than this is probably not only a flake.
const LARGE: u64 = 100 << 20;
const MANY: usize = 1000;

/// No system accepts a longer path in a link.
const MAX_LINK: u64 = 64 << 10;

/// The whole source of a flake. Nix evaluates a flake with everything that Git knows in its worktree or in a commit, or
/// with a whole folder outside of Git.
#[derive(Debug)]
pub struct Source {
    /// Without links
    root: PathBuf,
    /// All paths in Git. Nothing outside of Git.
    files: Option<BTreeSet<PathBuf>>,
    /// Where the files are if they do not come from the folder
    commit: Option<Box<(Commit, BTreeMap<PathBuf, Entry>)>>,
}

/// What a part of a source is like
enum Part {
    File {
        is_executable: bool,
        hash: Output<Sha256>,
    },
    /// The hash of where it leads
    Link(Output<Sha256>),
    Folder,
}

/// Parts of a source that decide about something, relative to it.
#[derive(Debug, Clone, Copy)]
pub struct Parts<'a> {
    /// Their content counts.
    pub files: &'a [PathBuf],
    /// Where they lead counts.
    pub links: &'a [PathBuf],
    /// The names in them count.
    pub folders: &'a [PathBuf],
}

/// How to copy a source.
pub struct Copying<'a> {
    pub stopped: &'a dyn Fn() -> bool,
    /// Called once with the folder if it is a large one outside of Git.
    pub large: &'a dyn Fn(&Path),
}

impl Source {
    /// Fails if the list cannot be that of a worktree.
    pub fn new(root: PathBuf, files: Option<Vec<Vec<u8>>>) -> Result<Self> {
        let path = |bytes: Vec<u8>| PathBuf::from(OsString::from_vec(bytes));
        let files = files.map(|files| {
            let files = files.into_iter().map(path);
            files.filter(|path| is_inside(path)).collect()
        });
        if let Some(files) = &files {
            check(files)?;
        }
        Ok(Self {
            root,
            files,
            commit: None,
        })
    }

    /// The files of a commit, whatever there is in the folder.
    pub fn of_commit(root: PathBuf, commit: Commit) -> Result<Self> {
        let entries = commit.entries()?;
        let paths = entries.iter().map(|entry| entry.path.clone()).collect();
        let source = Self::new(root, Some(paths))?;
        let entries = entries.into_iter().map(|entry| {
            let path = PathBuf::from(OsString::from_vec(entry.path.clone()));
            (path, entry)
        });
        Ok(Self {
            commit: Some(Box::new((commit, entries.collect()))),
            ..source
        })
    }

    /// The folder of the project. If there are several worktrees, it is one of them.
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// The hash of the commit, if there is one
    pub fn commit(&self) -> Option<&str> {
        self.commit.as_ref().map(|commit| commit.0.id.as_str())
    }

    /// The same source in the place where it was copied to
    pub fn at(&self, copy: &Path) -> Self {
        Self {
            root: copy.to_owned(),
            files: self.files.clone(),
            commit: None,
        }
    }

    /// Whether Nix sees this file, if it exists.
    pub fn has(&self, path: &Path) -> bool {
        self.files.as_ref().is_none_or(|files| files.contains(path))
    }

    /// Copies everything to an empty folder, a path without links. Neither leaves the source nor the
    /// copy, whatever happens to the source in the meantime. Returns how many files had no place,
    /// because another one has almost the same name.
    pub fn copy_to(&self, target: &Path, copying: &Copying) -> Result<usize> {
        let paths = self.paths(copying.stopped)?;
        let mut copy = Tree::create_in(target)?;
        if let Some((commit, entries)) = self.commit.as_deref() {
            let paths: Vec<_> = paths.iter().map(PathBuf::as_path).collect();
            return copy_commit(commit, entries, &paths, &mut copy, copying.stopped);
        }
        let mut source = self.tree()?;
        let mut left_out = 0;
        let (mut size, mut is_large) = (0, false);
        for (count, path) in paths.iter().enumerate() {
            ensure!(!(copying.stopped)(), "interrupted");
            let context = || format!("cannot copy {}", self.root.join(path).display());
            // Git may not know yet that it was deleted.
            let Some(item) = source.item(path).with_context(context)? else {
                continue;
            };
            if let Item::File(file) = &item {
                size += file.metadata().with_context(context)?.len();
            }
            if self.files.is_none() && !is_large && (size > LARGE || count > MANY) {
                is_large = true;
                (copying.large)(&self.root);
            }
            if !copy.write(path, item).with_context(context)? {
                left_out += 1;
            }
        }
        Ok(left_out)
    }

    /// Stands for everything that can change what a flake is, if Nix has only used these parts of the
    /// source. Some things matter without being read: a new file can change what a flake finds in a
    /// folder, or whether it finds something at all. That is why the names of all files for Nix count,
    /// and everything directly in the given folders.
    ///
    /// Fails if a part is missing and `complete` is set.
    pub fn state(
        &self,
        parts: Parts,
        complete: bool,
        stopped: &dyn Fn() -> bool,
    ) -> Result<String> {
        let mut hasher = Sha256::new();
        let paths: Vec<_> = parts.files.iter().chain(parts.links).collect();
        let found = match self.commit.as_deref() {
            Some((commit, entries)) => parts_of_commit(commit, entries, &paths, stopped)?,
            None => self.parts_of_folder(&paths, stopped)?,
        };
        for (path, part) in paths.into_iter().zip(found) {
            add(&mut hasher, path);
            // Nix no longer sees what was removed from Git, also if the file is still there. This is no error for a new
            // shell: where upper and lower case are the same, the VM can report another spelling than Git.
            if !self.has(path) {
                hasher.update(b"?");
            }
            match part {
                Some(Part::File {
                    is_executable,
                    hash,
                }) => {
                    let kind: &[u8] = if is_executable { b"x" } else { b"-" };
                    hasher.update(kind);
                    hasher.update(hash);
                }
                Some(Part::Link(hash)) => {
                    hasher.update(b"l");
                    hasher.update(hash);
                }
                other => {
                    ensure!(
                        !complete,
                        "the dev shell depends on {}, which hotdesk cannot compare",
                        path.display()
                    );
                    hasher.update(if other.is_some() { b"d" } else { b"0" });
                }
            }
        }

        let folders: HashSet<&Path> = parts.folders.iter().map(PathBuf::as_path).collect();
        let mut names = BTreeSet::new();
        for path in self.paths(stopped)?.iter() {
            if path.extension() == Some(OsStr::new("nix")) || path.ends_with(LOCK) {
                names.insert(path.clone());
            }
            let mut inner = path.as_path();
            while let Some(folder) = inner.parent() {
                if folders.contains(folder) {
                    names.insert(inner.to_owned());
                }
                inner = folder;
            }
        }
        // What a commit lists is there.
        let mut tree = match self.commit {
            Some(_) => None,
            None => Some(self.tree()?),
        };
        for name in names {
            ensure!(!stopped(), "interrupted");
            let exists = match &mut tree {
                Some(tree) => tree.has(&name)?,
                None => true,
            };
            if exists {
                add(&mut hasher, &name);
            }
        }
        Ok(hex(&hasher.finalize()))
    }

    fn parts_of_folder(
        &self,
        paths: &[&PathBuf],
        stopped: &dyn Fn() -> bool,
    ) -> Result<Vec<Option<Part>>> {
        let mut tree = self.tree()?;
        let mut parts = Vec::new();
        for path in paths {
            ensure!(!stopped(), "interrupted");
            let context = || format!("cannot read {}", self.root.join(path).display());
            let item = if is_inside(path) {
                tree.item(path).with_context(context)?
            } else {
                None
            };
            parts.push(match item {
                Some(Item::File(file)) => Some(Part::File {
                    is_executable: is_executable(&file)?,
                    hash: hash(file, stopped).with_context(context)?,
                }),
                Some(Item::Link(target)) => Some(Part::Link(Sha256::digest(target))),
                Some(Item::Folder) => Some(Part::Folder),
                None => None,
            });
        }
        Ok(parts)
    }

    fn tree(&self) -> Result<Tree> {
        Tree::open(&self.root).with_context(|| format!("cannot open {}", self.root.display()))
    }

    /// Everything in the source, in the order in which a tree is quick.
    fn paths(&self, stopped: &dyn Fn() -> bool) -> Result<Cow<'_, BTreeSet<PathBuf>>> {
        if let Some(files) = &self.files {
            return Ok(Cow::Borrowed(files));
        }
        let mut tree = self.tree()?;
        let mut paths = BTreeSet::new();
        let mut folders = vec![PathBuf::new()];
        while let Some(folder) = folders.pop() {
            ensure!(!stopped(), "interrupted");
            let names = tree
                .list(&folder)
                .with_context(|| format!("cannot read {}", self.root.join(&folder).display()))?;
            for (name, is_folder) in names {
                // Those of other repositories can contain passwords for a server.
                if name == ".git" {
                    continue;
                }
                let path = folder.join(name);
                if is_folder {
                    folders.push(path.clone());
                }
                paths.insert(path);
            }
        }
        Ok(Cow::Owned(paths))
    }
}

/// Reads these paths of a commit. `read` gets the position in the list, and what is there unless it is a submodule.
fn read_commit(
    commit: &Commit,
    entries: &BTreeMap<PathBuf, Entry>,
    paths: &[impl AsRef<Path>],
    stopped: &dyn Fn() -> bool,
    read: &mut dyn FnMut(usize, Kind, &mut dyn Read) -> Result<()>,
) -> Result<()> {
    let wanted: Vec<_> = paths
        .iter()
        .enumerate()
        .filter_map(|(number, path)| Some((number, entries.get(path.as_ref())?)))
        .filter(|(_, entry)| entry.kind != Kind::Submodule)
        .collect();
    let ids: Vec<_> = wanted.iter().map(|(_, entry)| entry.id.as_str()).collect();
    commit.read(&ids, &mut |position, content| {
        ensure!(!stopped(), "interrupted");
        let Some((number, entry)) = wanted.get(position) else {
            return Ok(());
        };
        read(*number, entry.kind, &mut Stoppable(content, stopped))
            .with_context(|| format!("cannot use {}", OsStr::from_bytes(&entry.path).display()))
    })
}

fn copy_commit(
    commit: &Commit,
    entries: &BTreeMap<PathBuf, Entry>,
    paths: &[&Path],
    copy: &mut Tree,
    stopped: &dyn Fn() -> bool,
) -> Result<usize> {
    let mut left_out = 0;
    for path in paths {
        // Git leaves an empty folder for it.
        if entries.get(*path).is_some_and(is_submodule) && !copy.write(path, Item::Folder)? {
            left_out += 1;
        }
    }
    read_commit(
        commit,
        entries,
        paths,
        stopped,
        &mut |number, kind, content| {
            let Some(path) = paths.get(number) else {
                return Ok(());
            };
            let is_written = match kind {
                Kind::File { is_executable } => copy.write_file(path, is_executable, content)?,
                _ => copy.write(path, Item::Link(link(content)?))?,
            };
            if !is_written {
                left_out += 1;
            }
            Ok(())
        },
    )?;
    Ok(left_out)
}

fn parts_of_commit(
    commit: &Commit,
    entries: &BTreeMap<PathBuf, Entry>,
    paths: &[&PathBuf],
    stopped: &dyn Fn() -> bool,
) -> Result<Vec<Option<Part>>> {
    let mut parts: Vec<_> = paths
        .iter()
        .map(|path| {
            let is_folder = entries.get(*path).is_some_and(is_submodule);
            is_folder.then_some(Part::Folder)
        })
        .collect();
    read_commit(
        commit,
        entries,
        paths,
        stopped,
        &mut |number, kind, content| {
            if let Some(part) = parts.get_mut(number) {
                *part = Some(match kind {
                    Kind::File { is_executable } => Part::File {
                        is_executable,
                        hash: hash(content, stopped)?,
                    },
                    _ => Part::Link(Sha256::digest(link(content)?)),
                });
            }
            Ok(())
        },
    )?;
    Ok(parts)
}

fn is_submodule(entry: &Entry) -> bool {
    entry.kind == Kind::Submodule
}

fn link(content: &mut dyn Read) -> io::Result<Vec<u8>> {
    let mut target = Vec::new();
    content.take(MAX_LINK).read_to_end(&mut target)?;
    Ok(target)
}

/// In a worktree, nothing is a file and a folder at once. A forged list could say so to have files
/// written through a link.
fn check(files: &BTreeSet<PathBuf>) -> Result<()> {
    // Whatever is in a folder comes right after it.
    for (path, next) in files.iter().zip(files.iter().skip(1)) {
        ensure!(
            !next.starts_with(path),
            "Git lists {} as a file and as a folder. If there is a conflict, resolve it first",
            path.display()
        );
    }
    Ok(())
}

fn add(hasher: &mut Sha256, path: &Path) {
    hasher.update(path.as_os_str().as_bytes());
    hasher.update([0]);
}

/// Lets a signal end the work on a huge file.
struct Stoppable<'a, R>(R, &'a dyn Fn() -> bool);

impl<R: Read> Read for Stoppable<'_, R> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        if self.1() {
            return Err(io::Error::other("interrupted"));
        }
        self.0.read(buffer)
    }
}

fn hash(file: impl Read, stopped: &dyn Fn() -> bool) -> io::Result<Output<Sha256>> {
    let mut hasher = Sha256::new();
    io::copy(&mut Stoppable(file, stopped), &mut hasher)?;
    Ok(hasher.finalize())
}

/// Whether a path only leads downwards.
fn is_inside(path: &Path) -> bool {
    path.file_name().is_some()
        && path
            .components()
            .all(|part| matches!(part, Component::Normal(_)))
}

pub fn hex(hash: &Output<Sha256>) -> String {
    format!("{hash:x}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        fs::{self, Permissions},
        os::unix::fs::{MetadataExt, PermissionsExt, symlink},
        sync::atomic::{AtomicBool, Ordering},
        thread,
    };
    use tempfile::TempDir;

    struct Fixture {
        _folder: TempDir,
        root: PathBuf,
    }

    impl Fixture {
        fn new(files: &[&str]) -> Self {
            let folder = tempfile::tempdir().unwrap();
            let root = fs::canonicalize(folder.path()).unwrap();
            let fixture = Self {
                _folder: folder,
                root,
            };
            for file in files {
                fixture.write(file, file);
            }
            fixture
        }

        fn write(&self, path: &str, content: &str) {
            let path = self.root.join("source").join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, content).unwrap();
        }

        fn source(&self, files: Option<&[&str]>) -> Source {
            let files = files.map(|files| files.iter().map(|f| f.as_bytes().to_vec()).collect());
            Source::new(self.root.join("source"), files).unwrap()
        }

        /// The paths of everything in the copy, except for folders.
        fn copy(&self, source: &Source) -> Vec<String> {
            let target = self.root.join("copy");
            let _ = fs::remove_dir_all(&target);
            fs::create_dir(&target).unwrap();
            copy(source, &target).unwrap();
            files_in(&target)
        }
    }

    fn copy(source: &Source, target: &Path) -> Result<usize> {
        source.copy_to(
            target,
            &Copying {
                stopped: &|| false,
                large: &|_| {},
            },
        )
    }

    fn files_in(folder: &Path) -> Vec<String> {
        let mut folders = vec![folder.to_owned()];
        let mut found = Vec::new();
        while let Some(inner) = folders.pop() {
            for entry in fs::read_dir(inner).unwrap() {
                let path = entry.unwrap().path();
                if path.symlink_metadata().unwrap().is_dir() {
                    folders.push(path);
                } else {
                    let path = path.strip_prefix(folder).unwrap();
                    found.push(path.to_str().unwrap().to_owned());
                }
            }
        }
        found.sort();
        found
    }

    /// What decides if Nix has read this.
    fn state(source: &Source, files: &[&str], folders: &[&str]) -> String {
        let paths = |paths: &[&str]| paths.iter().map(PathBuf::from).collect::<Vec<_>>();
        let parts = Parts {
            files: &paths(files),
            links: &[],
            folders: &paths(folders),
        };
        source.state(parts, false, &|| false).unwrap()
    }

    #[test]
    fn only_files_that_git_knows_are_copied() {
        let fixture = Fixture::new(&["a.nix", "b/run", "b/secret", "module/file"]);
        let run = fixture.root.join("source/b/run");
        fs::set_permissions(run, Permissions::from_mode(0o755)).unwrap();
        symlink("b/run", fixture.root.join("source/link")).unwrap();
        let files = [
            "a.nix",
            "b/run",
            "deleted",
            "link",
            "module",
            "../a",
            "/etc/hosts",
        ];
        let source = fixture.source(Some(&files));
        assert!(source.has(Path::new("a.nix")));
        assert!(!source.has(Path::new("b/secret")));
        assert_eq!(fixture.copy(&source), ["a.nix", "b/run", "link"]);

        let copy = fixture.root.join("copy");
        assert!(copy.join("module").is_dir());
        assert_eq!(
            fs::read_link(copy.join("link")).unwrap(),
            Path::new("b/run")
        );
        let mode = |path| fs::metadata(copy.join(path)).unwrap().mode() & 0o777;
        assert_eq!((mode("a.nix"), mode("b/run")), (0o600, 0o700));

        fixture.write("b/.git/config", "password");
        let all = ["a.nix", "b/run", "b/secret", "link", "module/file"];
        assert_eq!(fixture.copy(&fixture.source(None)), all);
    }

    #[test]
    fn a_folder_that_became_a_link_is_not_followed() {
        let fixture = Fixture::new(&["a.nix"]);
        fs::create_dir(fixture.root.join("private")).unwrap();
        fs::write(fixture.root.join("private/key"), "secret").unwrap();
        symlink("../private", fixture.root.join("source/folder")).unwrap();
        let source = fixture.source(Some(&["a.nix", "folder/key"]));
        assert_eq!(fixture.copy(&source), ["a.nix"]);
        let mut tree = source.tree().unwrap();
        assert!(tree.item(Path::new("folder/key")).unwrap().is_none());
        assert_eq!(fixture.copy(&fixture.source(None)), ["a.nix", "folder"]);

        // The source itself, or a folder on the way to it
        symlink("private", fixture.root.join("moved")).unwrap();
        assert!(Tree::open(&fixture.root.join("moved")).is_err());
    }

    #[test]
    fn the_copy_is_never_left() {
        let fixture = Fixture::new(&["x/file"]);
        let forged = vec![b"x".to_vec(), b"x/file".to_vec()];
        assert!(Source::new(fixture.root.join("source"), Some(forged)).is_err());

        // Even if a link got into the copy somehow
        let (copied, outside) = (fixture.root.join("copy"), fixture.root.join("outside"));
        fs::create_dir(&copied).unwrap();
        fs::create_dir(&outside).unwrap();
        symlink(&outside, copied.join("x")).unwrap();
        assert_eq!(
            copy(&fixture.source(Some(&["x/file"])), &copied).unwrap(),
            1
        );
        assert_eq!(files_in(&outside), [""; 0]);
    }

    /// An agent forges Git's list, and replaces a link by a folder while the source is copied.
    #[test]
    fn a_source_that_changes_during_the_copy_cannot_write_elsewhere() {
        let fixture = Fixture::new(&["a"]);
        let (source, outside) = (fixture.root.join("source"), fixture.root.join("outside"));
        fs::create_dir(&outside).unwrap();
        let (link, folder) = (fixture.root.join("link"), fixture.root.join("folder"));
        symlink(&outside, &link).unwrap();
        fs::create_dir(&folder).unwrap();
        let mut files = vec![PathBuf::from("x")];
        for number in 0..200 {
            let name = format!("f{number:03}");
            fs::write(folder.join(&name), "chosen").unwrap();
            files.push(Path::new("x").join(name));
        }
        // Without the check of the list, so that the writing itself is tested
        let forged = Source {
            root: source.clone(),
            files: Some(files.into_iter().collect()),
            commit: None,
        };
        let done = AtomicBool::new(false);
        thread::scope(|scope| {
            scope.spawn(|| {
                let place = source.join("x");
                while !done.load(Ordering::SeqCst) {
                    for original in [&link, &folder] {
                        fs::rename(original, &place).unwrap();
                        thread::yield_now();
                        fs::rename(&place, original).unwrap();
                    }
                }
            });
            for number in 0..100 {
                let target = fixture.root.join(format!("copy{number}"));
                fs::create_dir(&target).unwrap();
                let _ = copy(&forged, &target);
                fs::remove_dir_all(&target).unwrap();
            }
            done.store(true, Ordering::SeqCst);
        });
        assert_eq!(files_in(&outside), [""; 0]);
    }

    #[test]
    fn names_that_the_host_cannot_tell_apart_do_not_stop_the_copy() {
        let fixture = Fixture::new(&["Name", "folder/a"]);
        // Only one of them exists where upper and lower case count.
        let source = fixture.source(Some(&["Name", "name", "folder/a", "Folder/a"]));
        let copied = fixture.copy(&source).join(" ").to_lowercase();
        assert_eq!(copied.split(' ').count(), 2, "{copied}");
    }

    #[test]
    fn new_names_are_noticed_where_they_matter() {
        let before = ["flake.nix", "nix/a.nix", "read/one", "other/one"];
        let fixture = Fixture::new(&before);
        let names = |more: &[&str]| {
            let source = fixture.source(Some(&[&before, more].concat()));
            state(&source, &[], &["read"])
        };
        let first = names(&[]);
        for path in [
            "nix/b.nix",
            "flake.lock",
            "read/two",
            "read/sub/file",
            "other/two",
        ] {
            // Only what Git knows and what exists counts.
            assert_eq!(names(&[path]), first, "{path}");
            fixture.write(path, "");
            assert_eq!(names(&[]), first, "{path}");
            assert_eq!(names(&[path]) == first, path == "other/two", "{path}");
        }
        let all = || state(&fixture.source(None), &[], &["read"]);
        for (path, matters) in [
            ("other/three", false),
            ("read/three", true),
            ("other/sub/new.nix", true),
        ] {
            let first = all();
            fixture.write(path, "");
            assert_eq!(all() != first, matters, "{path}");
        }
    }

    #[test]
    fn content_and_permissions_count() {
        let fixture = Fixture::new(&["a", "b"]);
        let state = || state(&fixture.source(Some(&["a", "b"])), &["a", "gone"], &[]);
        let first = state();
        fixture.write("b", "new");
        assert_eq!(state(), first);
        let a = fixture.root.join("source/a");
        fs::set_permissions(&a, Permissions::from_mode(0o755)).unwrap();
        let second = state();
        assert_ne!(second, first);
        fixture.write("a", "new");
        assert_ne!(state(), second);
    }

    #[test]
    fn a_file_that_git_no_longer_knows_is_noticed() {
        let fixture = Fixture::new(&["flake.nix", "a", "b"]);
        let names = |files: &[&str]| state(&fixture.source(Some(files)), &["flake.nix", "a"], &[]);
        let first = names(&["flake.nix", "a", "b"]);
        // It is still there, but Nix would not see it.
        assert_ne!(names(&["flake.nix", "b"]), first);
        assert_eq!(names(&["flake.nix", "a"]), first);
    }

    #[test]
    fn a_signal_ends_every_part_of_the_work() {
        let fixture = Fixture::new(&["a"]);
        for source in [fixture.source(None), fixture.source(Some(&["a"]))] {
            let parts = Parts {
                files: &["a".into()],
                links: &[],
                folders: &[],
            };
            assert!(source.state(parts, false, &|| true).is_err());
        }
    }
}

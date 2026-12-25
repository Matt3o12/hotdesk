//! What the user has answered: the group of each project that the configuration does not assign.
//!
//! A file for each project contains the group and the path. Whatever cannot be read or understood is an error. If
//! it counted as missing, a project of one client could be answered again, for the wrong group.

use std::{
    collections::BTreeMap,
    ffi::OsStr,
    fs::{self, DirBuilder, File},
    io::{ErrorKind, Write},
    os::unix::{ffi::OsStrExt, fs::DirBuilderExt},
    path::{Path, PathBuf},
    process,
};

use anyhow::{Context, Result, ensure};
use hotdesk_config::is_name;
use sha2::{Digest, Sha256};

/// The answers in one folder.
#[derive(Debug, Clone)]
pub struct Answers {
    folder: PathBuf,
}

impl Answers {
    /// The folder does not have to exist.
    pub fn new(folder: PathBuf) -> Self {
        Self { folder }
    }

    /// All of them, by the project. Fails if a single one is damaged, because nobody knows what it said.
    pub fn read(&self) -> Result<BTreeMap<PathBuf, String>> {
        let entries = match fs::read_dir(&self.folder) {
            Ok(entries) => entries,
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(BTreeMap::new()),
            Err(error) => {
                return Err(error)
                    .with_context(|| format!("cannot read {}", self.folder.display()));
            }
        };
        let mut answers = BTreeMap::new();
        for entry in entries {
            let entry = entry.with_context(|| format!("cannot read {}", self.folder.display()))?;
            // Never an answer. It can be left over from a write that was interrupted.
            if entry.file_name().as_bytes().starts_with(b".") {
                continue;
            }
            let file = entry.path();
            let (project, group) = read(&file).with_context(|| {
                format!(
                    "{} should contain the project group of a project, but cannot be used. If you delete it, hotdesk \
                     asks again",
                    file.display()
                )
            })?;
            answers.insert(project, group);
        }
        Ok(answers)
    }

    /// Replaces an earlier answer.
    pub fn set(&self, project: &Path, group: &str) -> Result<()> {
        let _lock = self.lock()?;
        self.write(project, group)
    }

    /// Stores the same answer for each folder that has none. Another hotdesk may have asked at the same time, and
    /// only the user may change what is stored. Returns all answers that count now.
    pub fn add(&self, folders: &[&Path], group: &str) -> Result<BTreeMap<PathBuf, String>> {
        let _lock = self.lock()?;
        let earlier = self.read()?;
        for folder in folders {
            if !earlier.contains_key(*folder) {
                self.write(folder, group)?;
            }
        }
        self.read()
    }

    /// Creates the folder if it is missing. Others only hold the lock for a moment.
    fn lock(&self) -> Result<File> {
        let lock = || {
            DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(&self.folder)?;
            let file = File::options()
                .create(true)
                .truncate(false)
                .write(true)
                .open(self.folder.join(".lock"))?;
            file.lock()?;
            Ok::<_, std::io::Error>(file)
        };
        lock().with_context(|| format!("cannot write to {}", self.folder.display()))
    }

    fn write(&self, project: &Path, group: &str) -> Result<()> {
        let content = [group.as_bytes(), b"\n", project.as_os_str().as_bytes()].concat();
        // Another hotdesk could read a file that is only half written.
        let new = self.folder.join(format!(".new-{}", process::id()));
        let write = || {
            let mut file = File::create(&new)?;
            file.write_all(&content)?;
            file.sync_all()?;
            fs::rename(&new, self.folder.join(name(project)))
        };
        write().with_context(|| format!("cannot write to {}", self.folder.display()))
    }

    /// Returns whether there was an answer.
    pub fn forget(&self, project: &Path) -> Result<bool> {
        let file = self.folder.join(name(project));
        match fs::remove_file(&file) {
            Ok(()) => Ok(true),
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(false),
            Err(error) => Err(error).with_context(|| format!("cannot delete {}", file.display())),
        }
    }
}

/// Paths can contain everything, and can be too long for a name.
fn name(project: &Path) -> String {
    format!("{:x}", Sha256::digest(project.as_os_str().as_bytes()))
}

fn read(file: &Path) -> Result<(PathBuf, String)> {
    ensure!(fs::symlink_metadata(file)?.is_file(), "it is not a file");
    let content = fs::read(file)?;
    let mut parts = content.splitn(2, |byte| *byte == b'\n');
    let group = parts.next().unwrap_or_default();
    let project = Path::new(OsStr::from_bytes(parts.next().unwrap_or_default()));
    let group = str::from_utf8(group).unwrap_or_default();
    ensure!(
        is_name(group) && file.file_name() == Some(OsStr::new(&name(project))),
        "it is damaged"
    );
    Ok((project.to_owned(), group.to_owned()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::{PermissionsExt, symlink};

    fn answers() -> (tempfile::TempDir, Answers) {
        let folder = tempfile::tempdir().unwrap();
        let answers = Answers::new(folder.path().join("state/projects"));
        (folder, answers)
    }

    #[test]
    fn answers_are_kept_replaced_and_forgotten() {
        let (_folder, answers) = answers();
        assert!(answers.read().unwrap().is_empty());
        let strange = Path::new(OsStr::from_bytes(b"/a\nb/\xff"));
        for (project, group) in [
            (Path::new("/a"), "work"),
            (strange, "work"),
            (Path::new("/a"), "personal"),
        ] {
            answers.set(project, group).unwrap();
        }
        let expected = [
            ("/a".into(), "personal".into()),
            (strange.to_owned(), "work".into()),
        ];
        assert_eq!(answers.read().unwrap(), BTreeMap::from(expected));
        // And the lock
        assert_eq!(fs::read_dir(&answers.folder).unwrap().count(), 3);
        assert!(answers.forget(strange).unwrap());
        assert!(!answers.forget(strange).unwrap());
        assert_eq!(answers.read().unwrap().len(), 1);
    }

    #[test]
    fn an_answer_is_not_replaced_by_asking() {
        let (_folder, answers) = answers();
        let project = Path::new("/a");
        let expected = BTreeMap::from([(project.to_owned(), "work".to_owned())]);
        assert_eq!(answers.add(&[project], "work").unwrap(), expected);
        assert_eq!(answers.add(&[project], "personal").unwrap(), expected);
        assert_eq!(answers.read().unwrap(), expected);
        let other = Path::new("/c");
        let both = answers.add(&[project, other], "personal").unwrap();
        assert_eq!(both.get(project).unwrap(), "work");
        assert_eq!(both.get(other).unwrap(), "personal");
        // Many at the same time
        let project = Path::new("/b");
        let add = |number: usize| {
            let answers = answers.clone();
            move || answers.add(&[project], &format!("g{number}")).unwrap()
        };
        std::thread::scope(|scope| {
            let threads: Vec<_> = (0..8).map(|number| scope.spawn(add(number))).collect();
            let found: Vec<_> = threads
                .into_iter()
                .map(|thread| thread.join().unwrap())
                .collect();
            let first = found.first().unwrap();
            assert!(found.iter().all(|other| other == first), "{found:?}");
        });
    }

    #[test]
    fn a_damaged_answer_is_not_a_missing_one() {
        let (folder, answers) = answers();
        let project = Path::new("/a");
        let file = answers.folder.join(name(project));
        for content in [
            "",
            "\n",
            "work",
            "work\n",
            "work\n/b",
            "work\n/a\n",
            "a b\n/a",
            "\n/a",
        ] {
            answers.set(project, "work").unwrap();
            fs::write(&file, content).unwrap();
            let error = format!("{:#}", answers.read().unwrap_err());
            assert!(error.contains("it is damaged"), "{content:?}: {error}");
            assert!(error.contains(&file.display().to_string()), "{error}");
        }
        answers.set(project, "work").unwrap();
        fs::rename(&file, folder.path().join("moved")).unwrap();
        symlink(folder.path().join("moved"), &file).unwrap();
        assert!(answers.read().is_err());
        fs::remove_file(&file).unwrap();
        fs::write(answers.folder.join("other"), "work\n/a").unwrap();
        assert!(answers.read().is_err());
    }

    #[test]
    fn an_unreadable_folder_is_an_error() {
        let (folder, answers) = answers();
        answers.set(Path::new("/a"), "work").unwrap();
        let set_mode = |mode| {
            let permissions = fs::Permissions::from_mode(mode);
            fs::set_permissions(&answers.folder, permissions).unwrap();
        };
        set_mode(0o000);
        // An administrator can read it anyway.
        let is_readable = fs::read_dir(&answers.folder).is_ok();
        let result = answers.read();
        set_mode(0o700);
        assert_eq!(result.is_ok(), is_readable);
        fs::write(folder.path().join("file"), "").unwrap();
        assert!(Answers::new(folder.path().join("file")).read().is_err());
        assert!(
            Answers::new(folder.path().join("file/projects"))
                .read()
                .is_err()
        );
    }
}

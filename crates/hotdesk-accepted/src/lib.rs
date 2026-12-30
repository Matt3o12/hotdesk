//! Remembers which settings of project files the user has accepted.
//!
//! Whoever can change an answer can give the next VM access to this computer. Answers are only compared with what the files
//! say and shown to the user, so no setting ever comes from here.
//!
//! Each folder has a file of its own, whose name is that of the folder, see [`hotdesk_stored`]. An agent can change to which
//! repository a folder belongs, but not where its answer is. Whatever cannot be read or does not match counts as no answer,
//! and the next one replaces it.

mod time;

use std::{
    fs::{self, File},
    io::ErrorKind,
    os::unix::ffi::OsStrExt,
    path::{Path, PathBuf},
    time::Duration,
};

use anyhow::{Context, Result};
use hotdesk_config::Written;
use hotdesk_stored::{VERSION, create_folder, name, read, write};
use serde::{Deserialize, Serialize};

pub use crate::time::{ago, now};

/// Others only hold the lock for a moment.
const LOCK_TIMEOUT: Duration = Duration::from_secs(10);
const LOCK: &str = ".lock";

/// Much more than the files of a project can have, because their relative paths are complete here.
const MAX_SIZE: u64 = 64 << 20;

/// What the user has accepted for a folder.
#[derive(Debug, Clone, PartialEq)]
pub struct Answer {
    /// The main worktree of the repository to which the folder belonged at that time, or the folder itself without Git.
    /// Nothing if this path is no text, because it cannot be written into the file.
    pub repository: Option<String>,
    /// When that was, see [`now`]
    pub accepted: u64,
    /// Empty if there were no project files. The user only got a message then.
    pub settings: Written,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Content {
    version: u32,
    folder: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    repository: Option<String>,
    accepted: u64,
    settings: Written,
}

/// The answers in one folder.
#[derive(Debug, Clone)]
pub struct Accepted {
    folder: PathBuf,
}

impl Accepted {
    /// The folder does not have to exist.
    pub fn new(folder: PathBuf) -> Self {
        Self { folder }
    }

    /// The answer for a folder, whatever repository it was in at that time
    pub fn read(&self, folder: &Path) -> Option<Answer> {
        let (found, answer) = read_file(&self.file(folder))?;
        (found == folder).then_some(answer)
    }

    /// Stores an answer, but only if that for this folder is still `earlier`. Otherwise, somebody has answered in the
    /// meantime, and an older decision would replace a newer one. If the answer comes from another folder, that one must not
    /// have changed either, or it would survive there after the user has deleted it. Returns whether it was stored.
    pub fn store(
        &self,
        folder: &Path,
        earlier: Option<&Answer>,
        source: Option<(&Path, &Answer)>,
        answer: Answer,
    ) -> Result<bool> {
        let key = folder.to_str();
        let key = key.with_context(|| format!("the path {} is no text", folder.display()))?;
        let _lock = self.lock()?;
        let is_same = |folder: &Path, answer| self.read(folder).as_ref() == answer;
        if !is_same(folder, earlier)
            || source.is_some_and(|(folder, answer)| !is_same(folder, Some(answer)))
        {
            return Ok(false);
        }
        let content = Content {
            version: VERSION,
            folder: key.to_owned(),
            repository: answer.repository,
            accepted: answer.accepted,
            settings: answer.settings,
        };
        write(&self.file(folder), &serde_json::to_vec_pretty(&content)?)?;
        Ok(true)
    }

    /// Everything that can be read, by folder. A session never needs this, because it knows its folder.
    pub fn all(&self) -> Result<Vec<(PathBuf, Answer)>> {
        let entries = match fs::read_dir(&self.folder) {
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
            entries => entries.with_context(|| format!("cannot read {}", self.folder.display()))?,
        };
        let mut all = Vec::new();
        for entry in entries {
            let file = entry?.path();
            all.extend(read_file(&file).filter(|(folder, _)| file == self.file(folder)));
        }
        all.sort_by(|(one, _), (other, _)| one.cmp(other));
        Ok(all)
    }

    /// Deletes the answers for these folders, also if they cannot be read, and all others for which `is_wanted` is true.
    /// Nobody can store another one in between. Returns for which folders there was one.
    pub fn delete(
        &self,
        folders: &[&Path],
        is_wanted: impl Fn(&Path, &Answer) -> bool,
    ) -> Result<Vec<PathBuf>> {
        if !self.folder.exists() {
            return Ok(Vec::new());
        }
        let _lock = self.lock()?;
        let found = self.find(folders, is_wanted)?;
        for folder in &found {
            let file = self.file(folder);
            fs::remove_file(&file).with_context(|| format!("cannot delete {}", file.display()))?;
        }
        Ok(found)
    }

    /// The same without deleting anything: for which folders there is one.
    pub fn find(
        &self,
        folders: &[&Path],
        is_wanted: impl Fn(&Path, &Answer) -> bool,
    ) -> Result<Vec<PathBuf>> {
        let all = self.all()?.into_iter();
        let wanted = all.filter(|(folder, answer)| is_wanted(folder, answer));
        let mut found: Vec<_> = wanted.map(|(folder, _)| folder).collect();
        for folder in folders {
            if !found.iter().any(|other| other == folder)
                && self.file(folder).symlink_metadata().is_ok()
            {
                found.push(folder.to_path_buf());
            }
        }
        Ok(found)
    }

    fn file(&self, folder: &Path) -> PathBuf {
        let name = name(folder.as_os_str().as_bytes());
        self.folder.join(format!("{name}.json"))
    }

    fn lock(&self) -> Result<File> {
        create_folder(&self.folder)?;
        hotdesk_stored::lock(&self.folder.join(LOCK), LOCK_TIMEOUT)
    }
}

/// Nothing if it is missing, damaged or from another version.
fn read_file(file: &Path) -> Option<(PathBuf, Answer)> {
    let content = read(file, MAX_SIZE).ok()??;
    let content: Content = serde_json::from_slice(&content).ok()?;
    let answer = Answer {
        repository: content.repository,
        accepted: content.accepted,
        settings: content.settings,
    };
    (content.version == VERSION).then_some((content.folder.into(), answer))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        ffi::OsStr,
        os::unix::fs::{PermissionsExt, symlink},
        thread,
    };

    const MAIN: &str = "/Users/you/code/shop/main";
    const TREE: &str = "/Users/you/code/shop/feature1";

    fn accepted() -> (tempfile::TempDir, Accepted) {
        let folder = tempfile::tempdir().unwrap();
        let accepted = Accepted::new(folder.path().join("state/accepted"));
        (folder, accepted)
    }

    fn answer(memory: &str) -> Answer {
        let settings = format!(
            "{{\"memory\":\"{memory}\",\"mounts\":{{\"notes\":\"/Users/you/code/shop/notes\"}}}}"
        );
        Answer {
            repository: Some(MAIN.to_owned()),
            accepted: 1_798_476_000,
            settings: serde_json::from_str(&settings).unwrap(),
        }
    }

    fn store(accepted: &Accepted, folder: &str, earlier: Option<&Answer>, memory: &str) -> bool {
        accepted
            .store(Path::new(folder), earlier, None, answer(memory))
            .unwrap()
    }

    #[test]
    fn the_format_stays_the_same() {
        let (_folder, accepted) = accepted();
        assert!(store(&accepted, TREE, None, "8G"));
        // printf /Users/you/code/shop/feature1 | openssl dgst -sha3-256
        let name = "v1-1fc4a7d3b3052b94205a7c16e20713d54d75dedbd73262d439eabfbce7eafea0.json";
        let file = accepted.folder.join(name);
        let content: serde_json::Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
        let expected = r#"{
            "version": 1,
            "folder": "/Users/you/code/shop/feature1",
            "repository": "/Users/you/code/shop/main",
            "accepted": 1798476000,
            "settings": {
              "memory": "8G",
              "mounts": { "notes": "/Users/you/code/shop/notes" }
            }
          }"#;
        let expected: serde_json::Value = serde_json::from_str(expected).unwrap();
        assert_eq!(content, expected);
        let mode = |path: &Path| path.metadata().unwrap().permissions().mode() & 0o777;
        assert_eq!((mode(&accepted.folder), mode(&file)), (0o700, 0o600));
    }

    #[test]
    fn an_older_decision_never_replaces_a_newer_one() {
        let (_folder, accepted) = accepted();
        assert!(store(&accepted, MAIN, None, "1G"));
        assert!(!store(&accepted, MAIN, None, "2G"));
        assert!(!store(&accepted, MAIN, Some(&answer("3G")), "2G"));
        assert!(store(&accepted, MAIN, Some(&answer("1G")), "2G"));
        assert!(store(&accepted, TREE, None, "4G"));
        assert_eq!(accepted.read(Path::new(MAIN)), Some(answer("2G")));
        assert_eq!(accepted.read(Path::new(TREE)), Some(answer("4G")));
    }

    #[test]
    fn only_one_of_several_at_once_wins() {
        let (_folder, accepted) = accepted();
        let stored: usize = thread::scope(|scope| {
            let threads: Vec<_> = (0..8)
                .map(|_| scope.spawn(|| usize::from(store(&accepted, MAIN, None, "1G"))))
                .collect();
            threads.into_iter().map(|one| one.join().unwrap()).sum()
        });
        assert_eq!(stored, 1);
    }

    #[test]
    fn a_damaged_or_foreign_answer_is_none_and_gets_replaced() {
        let (folder, accepted) = accepted();
        let main = Path::new(MAIN);
        store(&accepted, MAIN, None, "1G");
        let file = accepted.file(main);
        let good = fs::read_to_string(&file).unwrap();
        for bad in [
            String::new(),
            good.chars().take(good.len() / 2).collect(),
            good.replace("\"version\": 1", "\"version\": 2"),
            good.replace("\"folder\": \"/Users/you", "\"folder\": \"/Users/other"),
            good.replace("\"accepted\"", "\"since\""),
            good.replace("\"accepted\"", "\"more\": 1, \"accepted\""),
            good.replace("\"1G\"", "null"),
        ] {
            assert_ne!(bad, good);
            fs::write(&file, bad).unwrap();
            assert_eq!(accepted.read(main), None);
            assert_eq!(accepted.all().unwrap(), []);
            assert!(store(&accepted, MAIN, None, "2G"));
            assert_eq!(accepted.read(main), Some(answer("2G")));
        }
        // Not even if it leads to a good one
        let elsewhere = folder.path().join("elsewhere");
        fs::write(&elsewhere, &good).unwrap();
        fs::remove_file(&file).unwrap();
        symlink(&elsewhere, &file).unwrap();
        assert_eq!(accepted.read(main), None);
        assert!(store(&accepted, MAIN, None, "2G"));
        assert_eq!(fs::read_to_string(elsewhere).unwrap(), good);
        assert_eq!(accepted.read(main), Some(answer("2G")));
    }

    #[test]
    fn answers_can_be_deleted() {
        let (_folder, accepted) = accepted();
        let folders = || {
            let all = accepted.all().unwrap().into_iter();
            all.map(|(folder, _)| folder).collect::<Vec<_>>()
        };
        let delete = |named: &[&str], start: &str| {
            let named: Vec<_> = named.iter().map(Path::new).collect();
            let is_wanted = |folder: &Path, answer: &Answer| {
                assert_eq!(answer.repository.as_deref(), Some(MAIN));
                folder.starts_with(start)
            };
            accepted.delete(&named, is_wanted).unwrap()
        };
        let none = [] as [PathBuf; 0];
        assert_eq!(delete(&[MAIN], "/"), none);
        assert!(!accepted.folder.exists());
        assert_eq!(folders(), none);
        for folder in [MAIN, TREE, "/other", "/more"] {
            store(&accepted, folder, None, "1G");
        }
        fs::write(accepted.folder.join("v2-a.json"), "{}").unwrap();
        assert_eq!(
            folders(),
            [TREE, MAIN, "/more", "/other"].map(PathBuf::from)
        );
        let gone = [TREE, "/more", "/unknown"];
        // Named, and also found
        assert_eq!(delete(&gone, "/more"), ["/more", TREE].map(PathBuf::from));
        assert_eq!(delete(&gone, "/more"), none);
        assert_eq!(delete(&[], "/other"), [PathBuf::from("/other")]);
        assert_eq!(folders(), [PathBuf::from(MAIN)]);
        // Also a damaged one
        fs::write(accepted.file(Path::new(MAIN)), "").unwrap();
        assert_eq!(delete(&[MAIN], "/"), [PathBuf::from(MAIN)]);
        assert!(!accepted.file(Path::new(MAIN)).exists());
    }

    #[test]
    fn a_deleted_answer_is_not_taken_over_any_more() {
        let (_folder, accepted) = accepted();
        let [main, tree] = [MAIN, TREE].map(Path::new);
        store(&accepted, MAIN, None, "1G");
        let source = accepted.read(main).unwrap();
        let take_over = || {
            let source = Some((main, &source));
            accepted.store(tree, None, source, answer("1G")).unwrap()
        };
        // This start has read the answer before, but stores it after the user has changed or deleted it.
        assert!(store(&accepted, MAIN, Some(&source), "2G"));
        assert!(!take_over());
        accepted.delete(&[], |_, _| true).unwrap();
        assert!(!take_over());
        assert_eq!(accepted.all().unwrap(), []);
        store(&accepted, MAIN, None, "1G");
        assert!(take_over());
    }

    #[test]
    fn nobody_takes_over_an_answer_while_all_are_deleted() {
        let (_folder, accepted) = accepted();
        store(&accepted, MAIN, None, "1G");
        thread::scope(|scope| {
            for number in 0..8 {
                let accepted = &accepted;
                scope.spawn(move || {
                    let folder = format!("/{number}");
                    let main = Path::new(MAIN);
                    while let Some(source) = accepted.read(main) {
                        let folder = Path::new(&folder);
                        let earlier = accepted.read(folder);
                        let source = Some((main, &source));
                        accepted
                            .store(folder, earlier.as_ref(), source, answer("1G"))
                            .unwrap();
                    }
                });
            }
            // The others wait for the lock meanwhile.
            accepted
                .delete(&[], |_, _| {
                    thread::sleep(Duration::from_millis(20));
                    true
                })
                .unwrap();
        });
        assert_eq!(accepted.all().unwrap(), []);
    }

    #[test]
    fn a_path_that_is_no_text() {
        let (_folder, accepted) = accepted();
        let strange = Path::new(OsStr::from_bytes(b"/\xff"));
        assert!(accepted.store(strange, None, None, answer("1G")).is_err());
        assert_eq!(accepted.read(strange), None);
        // That of the repository is only missing.
        let mut without = answer("1G");
        without.repository = None;
        let tree = Path::new(TREE);
        assert!(accepted.store(tree, None, None, without.clone()).unwrap());
        assert_eq!(accepted.read(tree), Some(without));
    }

    #[test]
    fn a_failure_keeps_the_earlier_answer() {
        let (_folder, accepted) = accepted();
        assert!(store(&accepted, TREE, None, "1G"));
        let set_mode = |mode| {
            let permissions = fs::Permissions::from_mode(mode);
            fs::set_permissions(&accepted.folder, permissions).unwrap();
        };
        set_mode(0o500);
        // Nothing stops the administrator, who runs the tests in some containers.
        let can_write = fs::write(accepted.folder.join("a"), "").is_ok();
        let stored = accepted.store(Path::new(TREE), Some(&answer("1G")), None, answer("2G"));
        set_mode(0o700);
        if !can_write {
            assert!(stored.is_err());
            assert_eq!(accepted.read(Path::new(TREE)), Some(answer("1G")));
        }
    }
}

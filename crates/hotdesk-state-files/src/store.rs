//! Copies from the host's Nix store.
//!
//! Many people manage the files of an agent with Nix, so that they are links into the store. The VM has a
//! store of its own. A copy at the same path makes such links work there.
//!
//! This is the only place outside of the agent's state from which files are copied. An agent can create
//! links in the state and change settings that name files, so it can get anything from the store into
//! the next VM. Every user of the host can read the store, so nothing secret should be in it, but
//! private things can be.

use std::{
    collections::BTreeMap,
    ffi::OsStr,
    fs,
    os::unix::fs::PermissionsExt,
    path::{Component, Path, PathBuf},
};

use hotdesk_rules::File;

use crate::{
    Check, Programs,
    script::{self, Interpreter},
};

const STORE: &str = "/nix/store";

/// Enough for any collection of skills. Without a limit, a link could make hotdesk copy the whole
/// store.
const MAX_FILES: usize = 2000;
const MAX_BYTES: u64 = 32 << 20;
const MAX_DEPTH: usize = 16;

/// Files and folders that are looked at. An agent could create many links that fail, and each of
/// them would delay the start.
const MAX_STEPS: usize = 10_000;

/// Collects files for the VM's store.
#[derive(Debug)]
pub struct Copies<'a> {
    store: &'a Path,
    programs: &'a Programs,
    files: BTreeMap<PathBuf, File>,
    /// Everything that was read, also in vain.
    bytes: u64,
    steps: usize,
}

impl<'a> Copies<'a> {
    pub fn new(programs: &'a Programs) -> Self {
        Self {
            store: Path::new(STORE),
            programs,
            files: BTreeMap::new(),
            bytes: 0,
            steps: 0,
        }
    }

    /// Takes another folder for the store. Only for tests
    pub fn of(store: &'a Path, programs: &'a Programs) -> Self {
        Self {
            store,
            ..Self::new(programs)
        }
    }

    pub fn into_files(self) -> impl Iterator<Item = File> {
        self.files.into_values()
    }

    /// Whether the path itself names something in a package, before any link is resolved.
    pub fn contains(&self, path: &Path) -> bool {
        path.strip_prefix(self.store).is_ok_and(|rest| {
            rest.components().next().is_some()
                && rest.components().all(|c| matches!(c, Component::Normal(_)))
        })
    }

    /// Reads a file, if the path itself names something in the store. It may be a link there, but must not lead out of it.
    pub fn read(&self, path: &Path) -> Option<Vec<u8>> {
        let real = self.contains(path).then(|| self.real(path))??;
        let metadata = fs::metadata(&real).ok()?;
        (metadata.is_file() && metadata.len() <= MAX_BYTES)
            .then(|| fs::read(&real).ok())
            .flatten()
    }

    /// Uses other content than the original has.
    pub fn insert(&mut self, path: &Path, content: Vec<u8>) {
        self.files.insert(path.to_owned(), File::new(path, content));
    }

    /// Copies a file, or a folder with everything in it. Either all of it is copied or nothing.
    /// Failed attempts also count towards the limits. When those are reached, nothing more is
    /// copied.
    pub fn add(&mut self, path: &Path) -> bool {
        let mut found = Vec::new();
        let is_complete = self.contains(path) && self.collect(path, 0, &mut found);
        if is_complete {
            for file in found {
                self.files.entry(file.target.clone()).or_insert(file);
            }
        }
        is_complete
    }

    /// The path without links, if that is also in the store. Nothing in there changes, so nobody can
    /// replace it before it is read.
    fn real(&self, path: &Path) -> Option<PathBuf> {
        fs::canonicalize(path)
            .ok()
            .filter(|real| self.contains(real))
    }

    fn collect(&mut self, path: &Path, depth: usize, found: &mut Vec<File>) -> bool {
        self.steps += 1;
        if self.steps > MAX_STEPS {
            return false;
        }
        if self.files.contains_key(path) {
            return true;
        }
        let Some(real) = self.real(path) else {
            return false;
        };
        let Ok(metadata) = fs::metadata(&real) else {
            return false;
        };
        if metadata.is_dir() {
            let Ok(entries) = fs::read_dir(&real) else {
                return false;
            };
            return depth < MAX_DEPTH
                && entries.into_iter().all(|entry| {
                    entry.is_ok_and(|entry| {
                        self.collect(&path.join(entry.file_name()), depth + 1, found)
                    })
                });
        }
        let bytes = self.bytes.saturating_add(metadata.len());
        if !metadata.is_file() || bytes > MAX_BYTES || self.files.len() + found.len() >= MAX_FILES {
            return false;
        }
        self.bytes = bytes;
        let Ok(content) = fs::read(&real) else {
            return false;
        };
        let executable = metadata.permissions().mode() & 0o100 != 0;
        found.push(File {
            target: path.to_owned(),
            content: if executable {
                self.adapt(content)
            } else {
                content
            },
            executable,
        });
        true
    }

    /// Scripts from Nix name an interpreter in the store, which the VM does not have. If it has
    /// one with the same name, use that.
    fn adapt(&self, content: Vec<u8>) -> Vec<u8> {
        let end = content
            .iter()
            .position(|byte| *byte == b'\n')
            .unwrap_or(content.len());
        let (line, rest) = content.split_at(end);
        let replaced = std::str::from_utf8(line)
            .ok()
            .and_then(|line| line.strip_prefix("#!"))
            .and_then(|line| {
                let line = line.trim();
                let (program, argument) = line.split_once(' ').unwrap_or((line, ""));
                let program = Path::new(program);
                let path = program
                    .starts_with(self.store)
                    .then(|| {
                        program
                            .file_name()
                            .and_then(|name| self.programs.find(name))
                    })
                    .flatten()?;
                let line = format!("#!{} {argument}", path.display());
                Some([line.trim_end().as_bytes(), rest].concat())
            });
        replaced.unwrap_or(content)
    }

    /// Whether the VM can probably run a file in the store: a script whose interpreter it has.
    pub fn runs(&self, path: &Path) -> Check {
        let Some(start) = self.real(path).and_then(|real| script::start(&real)) else {
            return Check::Missing;
        };
        match script::interpreter(&start) {
            Interpreter::None | Interpreter::MacOs => Check::Missing,
            Interpreter::Unknown => Check::Unknown,
            Interpreter::Name(name) => self.programs.has(OsStr::new(&name)).into(),
            // The copy is adapted.
            Interpreter::Path(path) if path.starts_with(self.store) => path
                .file_name()
                .is_some_and(|name| self.programs.has(name))
                .into(),
            Interpreter::Path(path) => self.programs.contains(&path).into(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    fn write(path: &Path, content: &str, mode: u32) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, content).unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
    }

    #[test]
    fn only_what_is_in_the_store_is_copied() {
        let folder = tempfile::tempdir().unwrap();
        let root = fs::canonicalize(folder.path()).unwrap();
        let store = root.join("store");
        let programs = Programs::new("/usr/bin/bash\n");
        write(&root.join("secret"), "secret", 0o600);
        write(&store.join("b/skill/SKILL.md"), "text", 0o444);
        let script = format!("#!{}/x/bin/bash -e\necho", store.display());
        write(&store.join("b/skill/run"), &script, 0o555);
        fs::create_dir(store.join("a")).unwrap();
        symlink(store.join("b/skill"), store.join("a/skill")).unwrap();
        symlink(root.join("secret"), store.join("a/out")).unwrap();
        symlink("../b", store.join("a/loop")).unwrap();
        symlink("../a", store.join("b/loop")).unwrap();

        let mut copies = Copies::of(&store, &programs);
        assert!(copies.add(&store.join("a/skill")));
        assert_eq!(copies.runs(&store.join("a/skill/run")), Check::Works);
        assert_eq!(copies.runs(&store.join("a/skill/SKILL.md")), Check::Missing);
        for wrong in [
            store.clone(),
            store.join("a/out"),
            // With links that lead out of it or in a circle
            store.join("a"),
            store.join("b"),
            store.join("../secret"),
            root.join("secret"),
        ] {
            assert!(!copies.add(&wrong), "{}", wrong.display());
        }
        assert_eq!(copies.read(&store.join("a/out")), None);
        let files: Vec<_> = copies.into_files().collect();
        assert_eq!(files.len(), 2);
        assert_eq!(files[0].target, store.join("a/skill/SKILL.md"));
        assert_eq!(files[1].content, b"#!/usr/bin/bash -e\necho");
        assert!(files[1].executable);
    }

    #[test]
    fn failed_attempts_count_towards_the_limits() {
        let folder = tempfile::tempdir().unwrap();
        let store = fs::canonicalize(folder.path()).unwrap().join("store");
        let programs = Programs::new("");
        write(&store.join("a/file"), "text", 0o444);
        write(&store.join("a/wrong/file"), "text", 0o444);
        symlink("/", store.join("a/wrong/out")).unwrap();

        let mut copies = Copies::of(&store, &programs);
        assert!(!copies.add(&store.join("a/wrong")));
        assert!(copies.add(&store.join("a/file")));
        let mut attempts = 0;
        while copies.steps <= MAX_STEPS {
            assert!(!copies.add(&store.join("a/missing")));
            attempts += 1;
        }
        assert!(attempts < MAX_STEPS);
        assert!(!copies.add(&store.join("a/file")));
        // What was copied before stays.
        assert_eq!(copies.into_files().count(), 1);

        let mut copies = Copies::of(&store, &programs);
        copies.bytes = MAX_BYTES - 6;
        assert!(copies.add(&store.join("a/file")));
        // Not copied again
        assert!(copies.add(&store.join("a/file")));
        assert!(!copies.add(&store.join("a/wrong/file")));
    }
}

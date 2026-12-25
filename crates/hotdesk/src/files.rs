//! Files that the configuration names, from the first check until they are read.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use hotdesk_config::Config;
use hotdesk_files::{Opened, check_place, open, place};
use hotdesk_folders::Folders;
use hotdesk_rules::{File, Rule};

/// More would make the start slow. A mount has no limit.
const MAX_SIZE: u64 = 16 << 20;

/// Opens files that the user has named.
#[derive(Clone, Copy)]
pub struct Reader<'a> {
    folders: &'a Folders,
    /// A folder that the VM can write to besides those of the project
    state: Option<&'a Path>,
}

impl<'a> Reader<'a> {
    pub fn new(folders: &'a Folders, state: Option<&'a Path>) -> Self {
        Self { folders, state }
    }

    /// Fails if a link that an agent can change leads to the file. It could name any file of the user.
    pub fn open(self, path: &Path, max: u64) -> Result<Opened> {
        self.folders
            .follow(path, self.state)
            .and_then(|real| open(&real, max))
            .with_context(|| format!("cannot use {}", path.display()))
    }
}

/// Copies for the VM.
pub struct Files<'a> {
    reader: Reader<'a>,
    files: Vec<Wanted>,
}

struct Wanted {
    source: PathBuf,
    target: PathBuf,
    /// For messages
    origin: String,
}

impl<'a> Files<'a> {
    /// Finds out whether all of them can be used. `others` are all other rules for the session.
    pub fn new(
        config: &Config,
        reader: Reader<'a>,
        home: &Path,
        mut others: Vec<Rule>,
    ) -> Result<Self> {
        let mut files = Vec::new();
        for (name, file, source) in config.files.active() {
            let origin = format!("the file '{name}' in the configuration in {source}");
            let find = || {
                reader.open(&file.source, MAX_SIZE)?;
                let target = place(&file.source, file.target.as_deref(), home)?;
                check_place(&target, &others)?;
                Ok::<_, anyhow::Error>(target)
            };
            let target = find().with_context(|| format!("cannot copy {origin}"))?;
            others.push(Rule::File(File::new(&target, [])));
            files.push(Wanted {
                source: file.source.clone(),
                target,
                origin,
            });
        }
        Ok(Self { reader, files })
    }

    /// Where they will be, without their content.
    pub fn places(&self) -> Vec<Rule> {
        let empty = |file: &Wanted| Rule::File(File::new(&file.target, []));
        self.files.iter().map(empty).collect()
    }

    /// Reads them.
    pub fn rules(&self) -> Result<Vec<Rule>> {
        self.files
            .iter()
            .map(|file| {
                self.read(file)
                    .with_context(|| format!("cannot copy {}", file.origin))
            })
            .collect()
    }

    fn read(&self, file: &Wanted) -> Result<Rule> {
        let opened = self.reader.open(&file.source, MAX_SIZE)?;
        Ok(Rule::File(File {
            target: file.target.clone(),
            executable: opened.executable,
            content: opened.read()?,
        }))
    }
}

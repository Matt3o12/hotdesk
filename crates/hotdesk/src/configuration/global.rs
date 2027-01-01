//! Finds and reads the global file.

use std::{
    collections::BTreeMap,
    fs,
    io::ErrorKind,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, bail};
use hotdesk_config::Global;

use super::ANY_HOME;
use crate::{cli::is_command, settings::named};

pub(super) const GLOBAL: &str = "HOTDESK_CONFIG";

/// The project groups in the global file. There are none without that file.
#[derive(Default)]
pub struct GroupFolders {
    pub file: PathBuf,
    /// As the user has written them
    pub folders: BTreeMap<String, Vec<PathBuf>>,
}

impl GroupFolders {
    /// Only needs the global file.
    pub fn load(home: &Path) -> Result<Self> {
        Ok(Self {
            file: find_global(home)?.0,
            folders: read_global(home)?.groups,
        })
    }

    pub fn names(&self) -> Vec<&str> {
        self.folders.keys().map(String::as_str).collect()
    }
}

/// Reads the global file. Fails if no profile could be used with it. Also says which file it is.
pub fn check_global(home: &Path) -> Result<(String, Global)> {
    let (file, exists) = find_global(home)?;
    let global = check_names(read_global(home)?, &file)?;
    Ok((describe_global(&file, exists), global))
}

/// Reads a global file for somebody who is not known, see [`super::Configuration::from_global`].
pub fn read_any_global(file: &Path) -> Result<Global> {
    let folder = hotdesk_places::default_configuration(Path::new(ANY_HOME));
    check_names(Global::read(file, &folder, Path::new(ANY_HOME))?, file)
}

pub(super) fn describe_global(file: &Path, exists: bool) -> String {
    let file = file.display();
    if exists {
        file.to_string()
    } else {
        format!("none, there is no {file}")
    }
}

/// Fails if a profile has the name of a command, or an alias like one.
pub(super) fn check_names(global: Global, file: &Path) -> Result<Global> {
    if let Some(name) = global.profiles.names().find(|name| is_command(name)) {
        bail!(
            "a profile in {} cannot be named '{name}', because that is a command",
            file.display()
        );
    }
    if let Some((alias, name)) = global
        .profiles
        .aliases()
        .find(|(alias, _)| is_command(alias))
    {
        bail!(
            "the profile '{name}' in {} cannot have the alias '{alias}', because that is a command",
            file.display()
        );
    }
    Ok(global)
}

/// What the global file says. Without one, there are only the defaults.
pub fn read_global(home: &Path) -> Result<Global> {
    match find_global(home)? {
        (file, true) => Global::read(&file, file.parent().unwrap_or(&file), home),
        (_, false) => Ok(Global::default()),
    }
}

/// The name of the profile that the user means. Without a usable file, nobody knows its short names.
pub fn real_name(word: &str, home: &Path) -> String {
    read_global(home).map_or_else(
        |_| word.to_owned(),
        |global| global.profiles.resolve(word).to_owned(),
    )
}

/// Where the global file is, if it exists
pub fn global_file(home: &Path) -> Option<PathBuf> {
    find_global(home)
        .ok()
        .filter(|(_, exists)| *exists)
        .map(|(file, _)| file)
}

/// The global file, and whether it exists.
pub(super) fn find_global(home: &Path) -> Result<(PathBuf, bool)> {
    if let Some(global) = named(GLOBAL)? {
        return Ok((global, true));
    }
    let global = hotdesk_places::configuration(home).join("config.toml");
    // A link that leads nowhere is a mistake, and not a missing file.
    match fs::symlink_metadata(&global) {
        Ok(_) => Ok((global, true)),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok((global, false)),
        Err(error) => Err(error).with_context(|| format!("cannot use {}", global.display())),
    }
}

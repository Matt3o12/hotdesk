//! Where hotdesk keeps its own files on the host. Nothing else decides about this.

use std::{
    env,
    ffi::OsString,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result};

/// The part of a folder that belongs to hotdesk
const NAME: &str = "hotdesk";

/// The folder with everything that can be deleted at any time.
pub fn cache(home: &Path) -> Result<PathBuf> {
    own("HOTDESK_CACHE_DIR", || {
        usual(env::var_os("XDG_CACHE_HOME"), home, ".cache")
    })
}

/// The folder with everything that nobody can create again.
pub fn state(home: &Path) -> Result<PathBuf> {
    own("HOTDESK_STATE_DIR", || {
        usual(env::var_os("XDG_STATE_HOME"), home, ".local/state")
    })
}

/// The folder in which hotdesk looks for the global file, unless the user has named that file.
pub fn configuration(home: &Path) -> PathBuf {
    usual(env::var_os("XDG_CONFIG_HOME"), home, ".config")
}

/// The same for somebody of whom only the home folder is known, and not the environment
pub fn default_configuration(home: &Path) -> PathBuf {
    usual(None, home, ".config")
}

/// An absolute path from a variable. An empty one counts as missing.
pub fn path(variable: &str) -> Result<Option<PathBuf>> {
    match env::var_os(variable).filter(|value| !value.is_empty()) {
        Some(value) => std::path::absolute(value)
            .map(Some)
            .with_context(|| format!("{variable} is not a usable path")),
        None => Ok(None),
    }
}

fn own(variable: &str, usual: impl FnOnce() -> PathBuf) -> Result<PathBuf> {
    Ok(path(variable)?.unwrap_or_else(usual))
}

/// hotdesk's part of a folder that all programs share. The XDG specification says that a relative path does not count.
fn usual(shared: Option<OsString>, home: &Path, default: &str) -> PathBuf {
    let shared = shared.map(PathBuf::from).filter(|path| path.is_absolute());
    shared.unwrap_or_else(|| home.join(default)).join(NAME)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_an_absolute_path_replaces_the_default() {
        let usual = |shared: Option<&str>| {
            super::usual(shared.map(OsString::from), Path::new("/home/me"), ".cache")
        };
        assert_eq!(usual(Some("/data/cache")), Path::new("/data/cache/hotdesk"));
        for shared in [
            None,
            Some(""),
            Some("cache"),
            Some("./cache"),
            Some("~/cache"),
        ] {
            assert_eq!(usual(shared), Path::new("/home/me/.cache/hotdesk"));
        }
    }
}

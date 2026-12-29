//! Reads the folder on the host in which an agent keeps its state.
//!
//! An agent can write to the folder, so nothing in it decides which files the next VM gets a copy of. The only exception
//! is the Nix store, see [`Copies`]. This does not know which agent it is.

mod from_host;
mod links;
mod preferences;
mod programs;
mod read;
pub mod script;
mod store;

use std::{
    fs::{self, DirBuilder},
    os::unix::fs::DirBuilderExt,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result};

pub use crate::{
    from_host::{FromHost, Kept, hide, is_plain, read_plain},
    links::{Places, copy_links, name_links},
    preferences::preferences,
    programs::{Check, Programs},
    read::{Content, read},
    store::Copies,
};

/// Creates an empty folder for the state, as the agent itself would do. Returns whether it was
/// missing.
pub fn create(folder: &Path) -> Result<bool> {
    if folder.exists() {
        return Ok(false);
    }
    DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(folder)
        .with_context(|| format!("cannot create {}", folder.display()))?;
    Ok(true)
}

/// The path without links, if the VM sees it. `folders` have the same path in the VM.
pub fn visible(path: &Path, folders: &[PathBuf]) -> Option<PathBuf> {
    // A link may lead somewhere else.
    let real = fs::canonicalize(path).unwrap_or_else(|_| path.to_owned());
    folders
        .iter()
        .any(|folder| real.starts_with(folder))
        .then_some(real)
}

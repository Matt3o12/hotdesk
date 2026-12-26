use std::{
    env,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, ensure};
use hotdesk_repository::Git;
use hotdesk_session::Tools;

use crate::backend::{self, Platform};

/// Where to find what hotdesk needs. The Nix package sets defaults for everything except
/// hotdesk's own folders.
#[derive(Debug)]
pub struct Settings {
    pub home: PathBuf,
    /// Can be deleted at any time.
    pub cache: PathBuf,
    /// What the user has decided. Nothing else can restore it.
    pub state: PathBuf,
    pub kernel: PathBuf,
    pub image: PathBuf,
    pub backend: Platform,
    pub git: Git,
    pub mke2fs: PathBuf,
    pub tools: Tools,
}

impl Settings {
    pub fn from_environment() -> Result<Self> {
        let home = home()?;
        let cache = cache(&home)?;
        let state = path("HOTDESK_STATE_DIR")?.unwrap_or_else(|| home.join(".local/state/hotdesk"));
        let tools = path("HOTDESK_TOOLS")?;
        let tool = |name: &str| match &tools {
            Some(folder) => folder.join(name),
            // Found through PATH
            None => Path::new(name).to_owned(),
        };
        Ok(Self {
            home,
            cache,
            state,
            kernel: required("HOTDESK_KERNEL")?,
            image: required("HOTDESK_IMAGE")?,
            backend: backend::new(tool),
            git: Git::new(tool("git")),
            mke2fs: tool("mke2fs"),
            tools: Tools {
                ssh: tool("ssh"),
                connect: tool("hotdesk-connect"),
                resize2fs: tool("resize2fs"),
                clipboard: cfg!(target_os = "macos").then(|| tool("hotdesk-clipboard")),
            },
        })
    }

    /// hotdesk's own folders, which no VM may see.
    pub fn own(&self) -> [&Path; 2] {
        [&self.cache, &self.state]
    }
}

/// The folder with everything that can be deleted at any time.
pub fn cache(home: &Path) -> Result<PathBuf> {
    Ok(path("HOTDESK_CACHE_DIR")?.unwrap_or_else(|| home.join(".cache/hotdesk")))
}

pub fn home() -> Result<PathBuf> {
    env::home_dir().context("the home folder is unknown")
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

fn required(variable: &str) -> Result<PathBuf> {
    let path = path(variable)?.with_context(|| {
        format!(
            "{variable} is not set. The Nix package of hotdesk does that, a plain build does not"
        )
    })?;
    existing(variable, path)
}

/// A path that a variable has named must not be missing.
pub fn existing(variable: &str, path: PathBuf) -> Result<PathBuf> {
    ensure!(
        path.exists(),
        "{variable} refers to {}, which does not exist",
        path.display()
    );
    Ok(path)
}

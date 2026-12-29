use std::{
    env::{self, VarError},
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, ensure};
use hotdesk_download::Programs;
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
    /// What the user has decided, and the states of agents that only VMs use. Nothing else can restore it.
    pub state: PathBuf,
    pub kernel: PathBuf,
    pub image: PathBuf,
    pub backend: Platform,
    pub git: Git,
    pub mke2fs: PathBuf,
    pub tools: Tools,
    /// Where versions of Claude come from
    pub claude: hotdesk_claude_release::Vendor,
    /// Where versions of Antigravity come from
    pub antigravity: hotdesk_antigravity_release::Vendor,
    /// Updates agents in the background.
    pub update_agent: PathBuf,
}

impl Settings {
    pub fn from_environment() -> Result<Self> {
        let home = home()?;
        let cache = cache(&home)?;
        let state = state(&home)?;
        let tools = path("HOTDESK_TOOLS")?;
        let tool = |name: &str| match &tools {
            Some(folder) => folder.join(name),
            // Found through PATH
            None => Path::new(name).to_owned(),
        };
        let programs = Programs {
            curl: tool("curl"),
            zstd: tool("zstd"),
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
            claude: hotdesk_claude_release::Vendor {
                server: variable("HOTDESK_CLAUDE_SERVER")?
                    .unwrap_or_else(|| hotdesk_claude_release::SERVER.to_owned()),
                key: path("HOTDESK_CLAUDE_KEY")?,
                tools: hotdesk_claude_release::Host {
                    programs: programs.clone(),
                    sqv: tool("sqv"),
                },
            },
            antigravity: hotdesk_antigravity_release::Vendor {
                server: variable("HOTDESK_ANTIGRAVITY_SERVER")?
                    .unwrap_or_else(|| hotdesk_antigravity_release::SERVER.to_owned()),
                tools: programs,
            },
            update_agent: tool("hotdesk-update-agent"),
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

    /// The only one of them of which a VM can see a part
    pub fn states(&self) -> PathBuf {
        states(&self.state)
    }
}

/// The same for this folder of hotdesk
pub fn states(state: &Path) -> PathBuf {
    state.join("states")
}

/// The folder with everything that nobody can create again.
pub fn state(home: &Path) -> Result<PathBuf> {
    Ok(path("HOTDESK_STATE_DIR")?.unwrap_or_else(|| home.join(".local/state/hotdesk")))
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

/// The text in a variable. An empty one counts as missing.
fn variable(name: &str) -> Result<Option<String>> {
    match env::var(name) {
        Ok(value) => Ok(Some(value).filter(|value| !value.is_empty())),
        Err(VarError::NotPresent) => Ok(None),
        Err(error) => Err(error).with_context(|| format!("cannot use {name}")),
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

/// The file that a variable names, if it is set. It must not be missing.
pub fn named(variable: &str) -> Result<Option<PathBuf>> {
    path(variable)?
        .map(|path| existing(variable, path))
        .transpose()
}

/// A path that a variable has named must not be missing.
fn existing(variable: &str, path: PathBuf) -> Result<PathBuf> {
    ensure!(
        path.exists(),
        "{variable} refers to {}, which does not exist",
        path.display()
    );
    Ok(path)
}

use std::{
    env,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, anyhow, bail, ensure};
use hotdesk_dev_shell::Choice;
use hotdesk_repository::Git;
use hotdesk_session::Tools;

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
    pub vfkit: PathBuf,
    pub git: Git,
    pub mke2fs: PathBuf,
    pub tools: Tools,
}

impl Settings {
    pub fn from_environment() -> Result<Self> {
        let home = env::home_dir().context("the home folder is unknown")?;
        let cache = path("HOTDESK_CACHE_DIR")?.unwrap_or_else(|| home.join(".cache/hotdesk"));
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
            vfkit: tool("vfkit"),
            git: Git::new(tool("git")),
            mke2fs: tool("mke2fs"),
            tools: Tools {
                ssh: tool("ssh"),
                connect: tool("hotdesk-connect"),
                resize2fs: tool("resize2fs"),
            },
        })
    }

    /// hotdesk's own folders, which no VM may see.
    pub fn own(&self) -> [&Path; 2] {
        [&self.cache, &self.state]
    }
}

/// The dev shell from the environment. An empty variable counts as missing, like for paths.
pub fn dev_shell() -> Result<Choice> {
    match env::var("HOTDESK_DEV_SHELL") {
        Ok(text) if !text.is_empty() => text
            .parse()
            .map_err(|error| anyhow!("HOTDESK_DEV_SHELL is not usable: {error}")),
        Err(env::VarError::NotUnicode(_)) => bail!("HOTDESK_DEV_SHELL is not usable"),
        _ => Ok(Choice::Project),
    }
}

/// The configuration of the project. There is none without the variable, but a wrong one is an error.
pub fn project_config() -> Result<Option<PathBuf>> {
    let variable = "HOTDESK_PROJECT_CONFIG";
    path(variable)?
        .map(|path| existing(variable, path))
        .transpose()
}

/// An absolute path from a variable. An empty one counts as missing.
fn path(variable: &str) -> Result<Option<PathBuf>> {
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

fn existing(variable: &str, path: PathBuf) -> Result<PathBuf> {
    ensure!(
        path.exists(),
        "{variable} refers to {}, which does not exist",
        path.display()
    );
    Ok(path)
}

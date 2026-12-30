use std::{
    env::{self, VarError},
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, ensure};
use hotdesk_backend::{Platform, tool};
use hotdesk_download::Programs;
use hotdesk_repository::Git;
use hotdesk_session::Tools;
use hotdesk_update_system::{Server, Updater};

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
    /// Whether the user has replaced the image that comes with hotdesk
    pub has_own_image: bool,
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
    /// Updates the system for VMs in the background.
    pub update_system: PathBuf,
    /// Folder with the programs, if there is one
    programs: Option<PathBuf>,
    /// Stands in for the servers of Debian.
    debian: Option<Server>,
}

impl Settings {
    pub fn from_environment() -> Result<Self> {
        let home = home()?;
        let cache = cache(&home)?;
        let state = state(&home)?;
        let folder = path("HOTDESK_TOOLS")?;
        let tool = |name: &str| tool(folder.as_deref(), name);
        let (image, has_own_image) = image()?;
        let programs = Programs {
            curl: tool("curl"),
            zstd: tool("zstd"),
        };
        Ok(Self {
            home,
            cache,
            state,
            kernel: required("HOTDESK_KERNEL")?,
            image,
            has_own_image,
            backend: hotdesk_backend::new(tool),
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
            update_system: tool("hotdesk-update-system"),
            debian: variable("HOTDESK_DEBIAN_SERVER")?
                .map(|url| {
                    let key = path("HOTDESK_DEBIAN_KEY")?;
                    let key = key.context("HOTDESK_DEBIAN_SERVER also needs HOTDESK_DEBIAN_KEY")?;
                    anyhow::Ok(Server { url, key })
                })
                .transpose()?,
            tools: Tools {
                ssh: tool("ssh"),
                connect: tool("hotdesk-connect"),
                resize2fs: tool("resize2fs"),
                clipboard: cfg!(target_os = "macos").then(|| tool("hotdesk-clipboard")),
            },
            programs: folder,
        })
    }

    /// What updates the system in the image of hotdesk
    pub fn updater(&self) -> Updater {
        Updater {
            cache: self.cache.clone(),
            kernel: self.kernel.clone(),
            image: self.image.clone(),
            tools: self.programs.clone(),
            server: self.debian.clone(),
        }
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

/// The folder with the image, and whether it is one of the user. The package names its own in another variable, so that both
/// can be told apart.
pub fn image() -> Result<(PathBuf, bool)> {
    const OWN: &str = "HOTDESK_IMAGE";
    match named("HOTDESK_SHIPPED_IMAGE")? {
        Some(image) if path(OWN)?.is_none() => Ok((image, false)),
        _ => Ok((required(OWN)?, true)),
    }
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

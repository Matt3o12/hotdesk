//! Gives a session the version of the agent that the user wants.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use hotdesk_agents::{FOLDER, Installed, Progress, Reason, SERIAL, rule};
use hotdesk_config::Agent as Wanted;
use hotdesk_notice::notice;
use hotdesk_rules::Rule;
use hotdesk_session::{Programs, Signals};

use crate::{configuration::Configuration, settings::Settings};

/// The disk with the agent, which every session may have
pub const DISKS: usize = 1;

/// What is installed from the Nix store
const PACKAGES: &str = "packages";

/// What a session needs for the agent. Nothing if it is the one that is a part of the image.
#[derive(Default)]
pub struct Agent {
    pub programs: Option<Programs>,
    pub rules: Vec<Rule>,
}

fn all(cache: &Path) -> PathBuf {
    cache.join("agents")
}

/// Deletes versions that are no longer needed.
pub fn clean(cache: &Path) -> Result<()> {
    hotdesk_agents::clean(&all(cache))
}

/// Finds mistakes that show on every computer.
pub fn check_text(configuration: &Configuration) -> Result<()> {
    with_package(configuration, hotdesk_nix_package::check_path)
}

/// Fails if the user has chosen an agent that cannot run in a VM. Changes nothing.
pub fn check(configuration: &Configuration) -> Result<()> {
    with_package(configuration, |package| {
        hotdesk_nix_package::check(package, hotdesk_claude::PROGRAM)
    })
}

fn with_package(
    configuration: &Configuration,
    check: impl FnOnce(&Path) -> Result<()>,
) -> Result<()> {
    match &configuration.agent {
        Some((Wanted::Package(package), source)) => {
            check(package).with_context(|| format!("cannot use the agent in {source}"))
        }
        None => Ok(()),
    }
}

/// Installs the agent first if this has not happened yet. If a signal asks hotdesk to end, that is the result.
pub fn get(
    configuration: &Configuration,
    settings: &Settings,
    signals: &Signals,
) -> Result<Result<Agent, i32>> {
    let Some((Wanted::Package(package), _)) = &configuration.agent else {
        return Ok(Ok(Agent::default()));
    };
    let result = install_package(package, settings, &|| signals.stop().is_some());
    if let Some(signal) = signals.stop() {
        // Errors are only a consequence.
        return Ok(Err(signal));
    }
    let program = package.join("bin").join(hotdesk_claude::PROGRAM);
    let script = hotdesk_nix_package::script(package, FOLDER);
    Ok(Ok(Agent {
        programs: Some(Programs {
            serial: SERIAL,
            disk: result.context("cannot install the agent")?,
        }),
        rules: vec![rule((hotdesk_claude::PROGRAM, &program), &script)],
    }))
}

fn install_package(
    package: &Path,
    settings: &Settings,
    stopped: &dyn Fn() -> bool,
) -> Result<PathBuf> {
    let installed = Installed::open(&all(&settings.cache), PACKAGES)?;
    let progress = Progress {
        waiting: &|| notice("waiting for another hotdesk, which installs an agent"),
        stopped,
    };
    let id = package.display().to_string();
    installed.find_or_create(&id, Reason::Chosen, &progress, |disk| {
        notice(format!(
            "preparing {} for VMs, once per version",
            package.display()
        ));
        hotdesk_nix_package::create_disk(package, disk, &settings.mke2fs, stopped)
    })
}

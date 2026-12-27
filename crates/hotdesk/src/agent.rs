//! Gives a session the version of the agent that the user wants.

use std::{
    cell::Cell,
    io::{IsTerminal, Write, stderr},
    path::{Path, PathBuf},
};

use anyhow::{Context, Result};
use hotdesk_agents::{FOLDER, Installed, Progress, Reason, SERIAL, rule};
use hotdesk_claude_install::{Installer, Listener, Progress as Download, State, Wanted};
use hotdesk_config::{Agent as Choice, Source};
use hotdesk_notice::notice;
use hotdesk_rules::Rule;
use hotdesk_session::{Programs, Signals};

use crate::{configuration::Configuration, settings::Settings};

/// The disk with the agent, which every session may have
pub const DISKS: usize = 1;

/// What is installed from the Nix store
const PACKAGES: &str = "packages";

/// Without a choice of the user
const NEWEST: &str = "latest";

/// What a session needs for the agent. Nothing if it starts without one.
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

/// Finds mistakes in all profiles that show on every computer, so that a profile does not only fail once somebody needs
/// it.
pub fn check_text(configuration: &Configuration) -> Result<()> {
    let mut agents = configuration.agents.iter();
    agents.try_for_each(|agent| check_with(agent, hotdesk_nix_package::check_path))
}

/// The same, but also fails if the package of this session cannot run in a VM. Changes nothing.
pub fn check(configuration: &Configuration) -> Result<()> {
    check_text(configuration)?;
    configuration.agent.as_ref().map_or(Ok(()), |agent| {
        check_with(agent, |package| {
            hotdesk_nix_package::check(package, hotdesk_claude::PROGRAM)
        })
    })
}

fn check_with(
    (choice, source): &(Choice, Source),
    check_package: impl FnOnce(&Path) -> Result<()>,
) -> Result<()> {
    match choice {
        Choice::Version(version) => Wanted::parse(version).map(drop),
        Choice::Package(package) => check_package(package),
    }
    .with_context(|| format!("cannot use the agent in {source}"))
}

/// What `hotdesk doctor` says about the installed version
pub enum Note {
    Hint(String),
    Warning(String),
}

/// Nothing if all is well.
pub fn note(configuration: &Configuration, settings: &Settings) -> Result<Option<Note>> {
    let Some(wanted) = wanted(configuration) else {
        return Ok(None);
    };
    let wanted = wanted?;
    let State { installed, error } = installer(settings).state(&wanted)?;
    Ok(match (installed, error) {
        (Some(_), None) => None,
        (Some(version), Some(error)) => Some(Note::Warning(format!(
            "the last update of Claude Code has failed, so sessions start with version {version}: {error}"
        ))),
        (None, None) => Some(Note::Hint(format!(
            "Claude Code ({wanted}) is not installed yet. The first session downloads it"
        ))),
        (None, Some(error)) => Some(Note::Warning(format!(
            "Claude Code ({wanted}) is not installed, and the last attempt has failed: {error}"
        ))),
    })
}

/// Nothing if the agent is a package.
fn wanted(configuration: &Configuration) -> Option<Result<Wanted>> {
    match &configuration.agent {
        Some((Choice::Package(_), _)) => None,
        Some((Choice::Version(version), _)) => Some(Wanted::parse(version)),
        None => Some(Wanted::parse(NEWEST)),
    }
}

fn installer(settings: &Settings) -> Installer {
    Installer {
        agents: all(&settings.cache),
        vendor: settings.vendor.clone(),
        mke2fs: settings.mke2fs.clone(),
    }
}

/// Installs the agent first if this has not happened yet. If a signal asks hotdesk to end, that is the result.
///
/// A shell can be useful without the agent, so it also starts if there is no internet for the first download.
pub fn get(
    configuration: &Configuration,
    settings: &Settings,
    signals: &Signals,
    is_shell: bool,
) -> Result<Result<Agent, i32>> {
    let stopped = || signals.stop().is_some();
    let result = match (&configuration.agent, wanted(configuration)) {
        (_, Some(wanted)) => match download(&wanted?, settings, &stopped) {
            Err(error) if is_shell && !stopped() => {
                notice(format!("starting without Claude Code: {error:#}"));
                return Ok(Ok(Agent::default()));
            }
            result => result.map(|disk| {
                let program = Path::new(FOLDER).join("bin").join(hotdesk_claude::PROGRAM);
                (disk, program, String::new())
            }),
        },
        (Some((Choice::Package(package), _)), None) => install_package(package, settings, &stopped)
            .map(|disk| {
                let program = package.join("bin").join(hotdesk_claude::PROGRAM);
                (disk, program, hotdesk_nix_package::script(package, FOLDER))
            }),
        (_, None) => return Ok(Ok(Agent::default())),
    };
    if let Some(signal) = signals.stop() {
        // Errors are only a consequence.
        return Ok(Err(signal));
    }
    let (disk, program, script) = result.context("cannot install the agent")?;
    Ok(Ok(Agent {
        programs: Some(Programs {
            serial: SERIAL,
            disk,
        }),
        rules: vec![rule((hotdesk_claude::PROGRAM, &program), &script)],
    }))
}

/// Looks for a new version for later sessions if it is time for that.
pub fn update(configuration: &Configuration, settings: &Settings) -> Result<()> {
    match wanted(configuration) {
        Some(wanted) => installer(settings).update_in_background(&wanted?, &settings.update_claude),
        None => Ok(()),
    }
}

fn waiting() {
    notice("waiting for another hotdesk, which installs an agent");
}

fn download(wanted: &Wanted, settings: &Settings, stopped: &dyn Fn() -> bool) -> Result<PathBuf> {
    let installer = installer(settings);
    if let Some(disk) = installer.find(wanted)? {
        return Ok(disk);
    }
    let display = Percentage::default();
    installer.install(
        wanted,
        &Listener {
            waiting: &waiting,
            started: &|version, bytes| {
                notice(format!(
                    "downloading Claude Code {version} ({} MB), once per version",
                    bytes.div_ceil(1_000_000)
                ));
                display.total.set(bytes);
            },
            progress: Download {
                done: &|bytes| display.show(bytes),
                stopped,
            },
        },
    )
}

/// Shows how much of a download is there, in one line of the terminal that disappears at the end.
#[derive(Default)]
struct Percentage {
    total: Cell<u64>,
    shown: Cell<Option<u64>>,
}

impl Percentage {
    fn show(&self, bytes: u64) {
        let Some(percentage) = (bytes * 100).checked_div(self.total.get()) else {
            return;
        };
        if self.shown.get() != Some(percentage) && stderr().is_terminal() {
            self.shown.set(Some(percentage));
            let _ = write!(stderr(), "\r{percentage:3} %");
        }
    }
}

impl Drop for Percentage {
    fn drop(&mut self) {
        if self.shown.get().is_some() {
            let _ = write!(stderr(), "\r\x1b[K");
        }
    }
}

fn install_package(
    package: &Path,
    settings: &Settings,
    stopped: &dyn Fn() -> bool,
) -> Result<PathBuf> {
    let installed = Installed::open(&all(&settings.cache), PACKAGES)?;
    let progress = Progress {
        waiting: &waiting,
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

//! Gives a session the version of the agent that the user wants.

use std::{
    cell::Cell,
    ffi::OsString,
    io::{IsTerminal, Write, stderr},
    path::{Path, PathBuf},
};

use anyhow::{Context, Result};
use hotdesk_agent_install::{Installer, Listener, State};
use hotdesk_agents::{FOLDER, Installed, Progress, Reason, SERIAL, rule};
use hotdesk_config::{Agent as Choice, BuiltIn, Source};
use hotdesk_download::Progress as Download;
use hotdesk_editor::Shortcut;
use hotdesk_extensions::{docker, nix};
use hotdesk_notice::notice;
use hotdesk_release::{Releases, Wanted};
use hotdesk_rules::{Plan, Rule};
use hotdesk_session::{Programs, Signals};
use tracing::warn;

use crate::{cli::Program, configuration::Configuration, settings::Settings, state::Login};

/// How many disks the agent needs, which are not in the plan
pub fn disks(configuration: &Configuration) -> usize {
    usize::from(configuration.agent.is_some())
}

/// What is installed from the Nix store
const PACKAGES: &str = "packages";

/// What a session needs for the agent. Nothing if it starts without one.
#[derive(Default)]
pub struct Agent {
    pub programs: Option<Programs>,
    pub rules: Vec<Rule>,
}

/// What users and packages call the program of an agent
pub fn program(agent: BuiltIn) -> &'static str {
    match agent {
        BuiltIn::Claude => hotdesk_claude::PROGRAM,
        BuiltIn::Antigravity => hotdesk_antigravity::PROGRAM,
    }
}

/// How the agent opens an editor for the prompt
pub fn shortcut(agent: BuiltIn) -> Shortcut {
    match agent {
        BuiltIn::Claude => Shortcut {
            agent: "Claude",
            key: hotdesk_claude::EDITOR_KEY,
            extension: hotdesk_claude::PROMPT_EXTENSION,
            name: "hotdesk-claude",
        },
        BuiltIn::Antigravity => Shortcut {
            agent: "Antigravity",
            key: hotdesk_antigravity::EDITOR_KEY,
            extension: hotdesk_antigravity::PROMPT_EXTENSION,
            name: "hotdesk-antigravity",
        },
    }
}

/// Whether an agent runs in the VM, and the command that starts it or the shell
pub fn command(agent: BuiltIn, wanted: &Program) -> (bool, Vec<OsString>) {
    match wanted {
        Program::Agent(arguments) => {
            let program = program(agent).into();
            let words = [program].into_iter().chain(arguments.iter().cloned());
            (true, words.collect())
        }
        Program::Shell(command) => (false, command.clone()),
    }
}

/// Adds what lets the agent's own sandbox for commands show what the VM shows. Returns what the user should know, too.
/// `current` is where the agent starts, and `has_docker` whether Docker is on.
pub fn with_open_sandbox(
    command: &[OsString],
    login: &Login,
    plan: &Plan,
    current: &Path,
    has_docker: bool,
) -> (Vec<OsString>, Vec<String>) {
    let (Login::Antigravity(section), Some((program, arguments))) = (login, command.split_first())
    else {
        return (command.to_vec(), Vec::new());
    };
    let mut shown = hotdesk_antigravity::Shown::new(plan, current);
    shown.readable.insert(nix::FOLDER.into());
    if has_docker {
        shown.writable.insert(docker::SOCKET.into());
    }
    let (arguments, warnings) = section.open_sandbox(arguments, &shown);
    let program = [program.clone()].into_iter();
    (program.chain(arguments).collect(), warnings)
}

/// The folder with everything that is installed
pub fn all(cache: &Path) -> PathBuf {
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
    configuration
        .agent
        .as_ref()
        .map_or(Ok(()), |(choice, source)| {
            let agent = configuration.built_in;
            check_with(&(agent, choice.clone(), source.clone()), |package| {
                hotdesk_nix_package::check(package, program(agent))
            })
        })
}

fn check_with(
    (agent, choice, source): &(BuiltIn, Choice, Source),
    check_package: impl FnOnce(&Path) -> Result<()>,
) -> Result<()> {
    match choice {
        Choice::Version(version) => parse(*agent, version).map(drop),
        Choice::Package(package) => check_package(package),
    }
    .with_context(|| format!("cannot use the agent in {source}"))
}

/// Not every vendor offers the same versions.
pub fn parse(agent: BuiltIn, version: &str) -> Result<Wanted> {
    match agent {
        BuiltIn::Claude => hotdesk_claude_release::parse(version),
        BuiltIn::Antigravity => hotdesk_antigravity_release::parse(version),
    }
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
    let agent = configuration.built_in;
    let State { installed, error } = installer(agent, settings).state(&wanted)?;
    Ok(match (installed, error) {
        (Some(_), None) => None,
        (Some(version), Some(error)) => Some(Note::Warning(format!(
            "the last update of {agent} has failed, so sessions start with version {version}: {error}"
        ))),
        (None, None) => Some(Note::Hint(format!(
            "{agent} ({wanted}) is not installed yet. The first session downloads it"
        ))),
        (None, Some(error)) => Some(Note::Warning(format!(
            "{agent} ({wanted}) is not installed, and the last attempt has failed: {error}"
        ))),
    })
}

/// Nothing if the agent is a package, or if there is none.
fn wanted(configuration: &Configuration) -> Option<Result<Wanted>> {
    match &configuration.agent {
        Some((Choice::Version(version), _)) => Some(parse(configuration.built_in, version)),
        Some((Choice::Package(_), _)) | None => None,
    }
}

pub fn installer(agent: BuiltIn, settings: &Settings) -> Installer<Box<dyn Releases>> {
    Installer {
        agents: all(&settings.cache),
        vendor: match agent {
            BuiltIn::Claude => Box::new(settings.claude.clone()),
            BuiltIn::Antigravity => Box::new(settings.antigravity.clone()),
        },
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
    let Some((choice, _)) = &configuration.agent else {
        return Ok(Ok(Agent::default()));
    };
    let stopped = || signals.stop().is_some();
    let (built_in, name) = (configuration.built_in, program(configuration.built_in));
    let result = match choice {
        Choice::Version(version) => {
            match download(built_in, &parse(built_in, version)?, settings, &stopped) {
                Err(error) if is_shell && !stopped() => {
                    notice(format!("starting without {built_in}: {error:#}"));
                    return Ok(Ok(Agent::default()));
                }
                result => result.map(|disk| {
                    let program = Path::new(FOLDER).join("bin").join(name);
                    (disk, program, String::new())
                }),
            }
        }
        Choice::Package(package) => install_package(package, settings, &stopped).map(|disk| {
            let program = package.join("bin").join(name);
            (disk, program, hotdesk_nix_package::script(package, FOLDER))
        }),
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
        rules: vec![rule((name, &program), &script)],
    }))
}

/// Looks for a new version for later sessions if it is time for that.
pub fn update(configuration: &Configuration, settings: &Settings) -> Result<()> {
    match wanted(configuration) {
        Some(wanted) => installer(configuration.built_in, settings)
            .update_in_background(&wanted?, &settings.update_agent),
        None => Ok(()),
    }
}

fn waiting() {
    notice("waiting for another hotdesk, which installs an agent");
}

fn download(
    agent: BuiltIn,
    wanted: &Wanted,
    settings: &Settings,
    stopped: &dyn Fn() -> bool,
) -> Result<PathBuf> {
    match installer(agent, settings).find(wanted)? {
        Some(disk) => Ok(disk),
        None => install(agent, wanted, settings, stopped),
    }
}

/// Installs what the user wants, also if there is an older version. Shows the progress.
pub fn install(
    agent: BuiltIn,
    wanted: &Wanted,
    settings: &Settings,
    stopped: &dyn Fn() -> bool,
) -> Result<PathBuf> {
    let display = Display::default();
    let result = installer(agent, settings).install(
        wanted,
        &Listener {
            waiting: &waiting,
            started: &|version, bytes| {
                let size = bytes.map(|bytes| format!(" ({}MB)", bytes.div_ceil(MB)));
                notice(format!(
                    "downloading {agent} {version}{}, once per version",
                    size.unwrap_or_default()
                ));
                display.total.set(bytes);
            },
            progress: Download {
                done: &|bytes| display.show(bytes),
                stopped,
            },
        },
    );
    if let Err(error) = &result
        && !stopped()
    {
        warn!("cannot install {agent}: {error:#}");
    }
    result
}

/// Shows how much of a download is there, in one line of the terminal that disappears at the end.
#[derive(Default)]
struct Display {
    /// Nothing if the vendor does not say it
    total: Cell<Option<u64>>,
    shown: Cell<Option<u64>>,
}

const MB: u64 = 1_000_000;

impl Display {
    fn show(&self, bytes: u64) {
        let (number, unit) = progress(bytes, self.total.get());
        if self.shown.get() != Some(number) && stderr().is_terminal() {
            self.shown.set(Some(number));
            let _ = write!(stderr(), "\r{number:3}{unit}");
        }
    }
}

/// As a percentage if possible
fn progress(bytes: u64, total: Option<u64>) -> (u64, &'static str) {
    let percentage = total.and_then(|total| (bytes * 100).checked_div(total));
    percentage.map_or((bytes / MB, "MB"), |percentage| (percentage, "%"))
}

impl Drop for Display {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_agent_has_its_own_program_and_versions() {
        let started = |agent| {
            let arguments = Program::Agent(vec!["--continue".into(), "".into()]);
            let (is_agent, command) = command(agent, &arguments);
            assert!(is_agent);
            command
        };
        assert_eq!(started(BuiltIn::Claude), ["claude", "--continue", ""]);
        assert_eq!(started(BuiltIn::Antigravity), ["agy", "--continue", ""]);
        let shell = Program::Shell(vec!["bash".into()]);
        let expected = (false, vec!["bash".into()]);
        assert_eq!(command(BuiltIn::Antigravity, &shell), expected);
        for agent in BuiltIn::ALL {
            let newest = (agent, Choice::default(), Source::Default);
            check_with(&newest, |_| panic!("not a version")).unwrap();
        }
        parse(BuiltIn::Claude, "stable").unwrap();
        parse(BuiltIn::Antigravity, "stable").unwrap_err();
    }

    #[test]
    fn progress_is_shown_with_and_without_a_total() {
        assert_eq!(progress(5, Some(10)), (50, "%"));
        assert_eq!(progress(5 * MB, None), (5, "MB"));
        assert_eq!(progress(5 * MB, Some(0)), (5, "MB"));
    }
}

mod backend;
mod caches;
mod cli;
mod completion;
mod configuration;
mod dev_shell;
mod doctor;
mod extensions;
mod files;
mod forward;
mod inputs;
mod list;
mod projects;
mod question;
mod settings;
mod trust;

use std::{
    collections::BTreeMap,
    env,
    ffi::OsString,
    io::{Write, stdout},
    path::{Path, PathBuf},
    process::ExitCode,
    thread,
};

use anyhow::{Context, Result};
use clap::Parser;
use hotdesk_config::{Config, Port};
use hotdesk_folders::{Added, Folders, Request};
use hotdesk_notice::notice;
use hotdesk_rules::Plan;
use hotdesk_running::Newcomer;
use hotdesk_session::{DiskGone, Outcome, Question, Setup, Signals, Wanted};
use signal_hook::low_level::emulate_default_handler;

use crate::{
    cli::{Cli, Program, SHELL, Task},
    configuration::Configuration,
    dev_shell::{DevShell, Wish},
    extensions::{Extensions, extensions},
    inputs::{ClaudeState, Inputs, Planned, claude_state, git},
    settings::Settings,
};

fn main() -> ExitCode {
    match completion::answer() {
        Ok(false) => {}
        Ok(true) => return ExitCode::SUCCESS,
        Err(error) => {
            hotdesk_notice::error(error);
            return ExitCode::FAILURE;
        }
    }
    let cli = Cli::parse();
    match start(&cli) {
        Ok(Outcome::Exited(status)) => ExitCode::from(status),
        Ok(Outcome::Stopped(signal)) => {
            // End in the way that whoever started hotdesk expects after this signal.
            let _ = emulate_default_handler(signal);
            ExitCode::FAILURE
        }
        Err(error) => {
            hotdesk_notice::error(format!("{error:#}"));
            ExitCode::FAILURE
        }
    }
}

fn start(cli: &Cli) -> Result<Outcome> {
    match cli.task()? {
        Task::Run(program) => return run(cli, &program, &Settings::from_environment()?),
        // This works everywhere, and without anything that a VM needs.
        Task::Config => {
            let home = settings::home()?;
            let configuration = Configuration::load(cli, &home)?;
            stdout().write_all(configuration.show(&home)?.as_bytes())?;
        }
        Task::Cache(action) => caches::command(action, &Settings::from_environment()?)?,
        Task::List => {
            let home = settings::home()?;
            list::command(&settings::cache(&home)?, &home)?;
        }
        Task::Forward(port, exclusive, session) => {
            let home = settings::home()?;
            forward::command(port, exclusive, session, &settings::cache(&home)?, &home)?;
        }
        Task::Doctor(file) => {
            let is_healthy = match file {
                Some(file) => doctor::contents(cli, file)?,
                None => doctor::everything(cli)?,
            };
            return Ok(Outcome::Exited(u8::from(!is_healthy)));
        }
        Task::Projects(action) => projects::command(action, &Settings::from_environment()?)?,
    }
    Ok(Outcome::Exited(0))
}

/// Runs a command in a VM.
fn run(cli: &Cli, program: &Program, settings: &Settings) -> Result<Outcome> {
    let Program { is_agent, command } = program;
    let configuration = Configuration::load(cli, &settings.home)?;
    let config = &configuration.config;
    let folders = folders(&configuration, &configuration.added, true, settings)?;
    mention(&folders);
    for message in configuration.notices(&|name| env::var_os(name)) {
        notice(message);
    }
    // A dev shell can take minutes. Find out before that whether the rest is possible.
    let state = state(&configuration, settings, &folders)?;
    let state = state.as_ref();
    configuration.check_out_of_reach(&folders, state.map(|state| state.folder.as_path()))?;
    // Before this, nothing of the project may reach a VM.
    projects::check(&configuration, settings, &folders)?;
    if let Some(state) = state {
        state.create()?;
    }
    let builds = caches::Builds::open(settings, &folders);
    let builds_folder = builds.as_ref().map(|builds| builds.folder.clone());
    let Extensions {
        nested,
        translator,
        rules: extensions,
    } = extensions(config, &settings.backend, builds_folder)?;
    let git = git(config, settings, &folders)?;
    let inputs = Inputs::new(config, settings, &folders, state, git, extensions)?;
    let cache_disks = caches::Disks::new(settings, &folders);

    let newcomer = newcomer(cli, &folders, settings)?;
    let signals = Signals::register()?;
    let nothing = Plan::new(Vec::new())?;
    let setup = setup(config, settings, &folders, &nothing);
    let remember = |answer: &[u8]| inputs.trust.remember(answer);
    let mut wish = Wish {
        choice: &configuration.dev_shell,
        refresh: cli.refresh_dev_shell,
        project: &folders.project,
        nix: &extensions::nix(config, None),
        check: &|folder| check_dev_shell(folder, &folders, settings),
    };
    loop {
        let shell = dev_shell::get(&wish, &settings.home, &settings.git, &setup, &signals)?;
        let (disk, programs) = match shell {
            DevShell::Plain => (None, Vec::new()),
            DevShell::Ready { disk, programs } => (Some(disk), programs),
            DevShell::Stopped(signal) => return Ok(Outcome::Stopped(signal)),
        };
        let planned = inputs.plan(&programs)?;
        for warning in planned.uncertain_warnings.iter().chain(&planned.warnings) {
            notice(warning);
        }
        let Planned { plan, .. } = planned;
        // In a shell, nobody knows whether Claude has asked the user.
        let question = planned.trust_question.filter(|_| *is_agent);

        // The start does not wait for this.
        let cache = settings.cache.clone();
        let cleaning = thread::spawn(move || dev_shell::clean(&cache));
        let command = if disk.is_some() && *is_agent {
            hotdesk_dev_shell::inside(command.clone())
        } else {
            command.clone()
        };
        let result = hotdesk_session::run(
            &Setup {
                newcomer: Some(newcomer.clone()),
                prepared: disk,
                nested,
                translator,
                command,
                plan: &plan,
                question: question.as_deref().map(|script| Question {
                    script,
                    answer: &remember,
                }),
                caches: Some(hotdesk_session::Caches {
                    open: &|kept, disk| cache_disks.open(kept, disk),
                    keep: &|kept, disk| cache_disks.keep(kept, disk),
                }),
                ..setup.clone()
            },
            &signals,
        );
        if signals.is_over() {
            return result;
        }
        if let Ok(Err(error)) = cleaning.join() {
            // This does not affect the session.
            notice(format!("cannot delete old dev shells: {error:#}"));
        }
        if !matches!(&result, Err(error) if error.is::<DiskGone>()) {
            caches::remove_old_worktrees(settings, &folders);
            if let Some(builds) = &builds {
                builds.shrink(&signals);
            }
            // A signal during the last steps counts like one before them.
            return match (result, signals.stop()) {
                (Ok(_), Some(signal)) => Ok(Outcome::Stopped(signal)),
                (result, _) => result,
            };
        }
        // Another hotdesk has cleaned up at the wrong moment.
        wish.refresh = false;
    }
}

/// Where Claude's state is, if there is a profile. Mentions what the user may not expect.
fn state(
    configuration: &Configuration,
    settings: &Settings,
    folders: &Folders,
) -> Result<Option<ClaudeState>> {
    if configuration.profile.is_none() {
        return Ok(None);
    }
    let state = claude_state(
        settings,
        folders,
        configuration.state.as_deref(),
        !configuration.is_own_profile,
    )?;
    if let Some(warning) = &state.warning {
        notice(warning);
    }
    Ok(Some(state))
}

/// The ports in the configuration, each with one of its names, and whether it is exclusive. Several can have the same
/// number. If one of them is exclusive, all are, because then nobody gets more than the user wants.
fn ports(config: &Config) -> BTreeMap<u16, (&str, bool)> {
    let mut ports = BTreeMap::new();
    for (name, Port { port, exclusive }, _) in config.ports.active() {
        let entry = ports.entry(port.get()).or_insert((name, false));
        entry.1 |= exclusive;
    }
    ports
}

/// How the session introduces itself to others. Fails if the user has chosen a name that is in use. The VM's start
/// checks that again, but a dev shell can take minutes before that.
fn newcomer(cli: &Cli, folders: &Folders, settings: &Settings) -> Result<Newcomer> {
    let runs = match cli.profile() {
        Some((name, true)) => name.into_owned(),
        _ => SHELL.to_owned(),
    };
    let newcomer = Newcomer {
        name: cli.name.clone(),
        project: folders.project.clone(),
        runs,
    };
    if newcomer.name.is_some() {
        let others = hotdesk_session::running(&settings.cache).sessions;
        let others: Vec<_> = others.into_iter().map(|other| other.session).collect();
        newcomer.choose_name(&others)?;
    }
    Ok(newcomer)
}

/// Everything of the host that the session sees, except for what belongs to the agent. `added` are the folders besides
/// the project. If `has_project` is false, the current folder does not matter, and the result is only good for checks.
fn folders(
    configuration: &Configuration,
    added: &[Added],
    has_project: bool,
    settings: &Settings,
) -> Result<Folders> {
    let request = Request {
        current: &env::current_dir().context("cannot use the current folder")?,
        added,
        other_worktrees: configuration.config.git.other_worktrees.value,
        home: &settings.home,
        own: &settings.own(),
    };
    let folders = if has_project {
        hotdesk_folders::find(&request, &settings.git)?
    } else {
        hotdesk_folders::find_without_project(&request, &settings.git)?
    };
    for own in settings.own() {
        hotdesk_folders::check_links(own, &folders.rules)
            .context("cannot use the folder for hotdesk's own data")?;
    }
    Ok(folders)
}

/// Returns the folder of a dev shell without links, or fails if a VM must not see it.
fn check_dev_shell(folder: &Path, folders: &Folders, settings: &Settings) -> Result<PathBuf> {
    hotdesk_folders::check_links(folder, &folders.rules)?;
    hotdesk_folders::check(folder, &settings.home, &settings.own())
}

/// What all VMs have in common.
fn setup<'a>(
    config: &Config,
    settings: &'a Settings,
    folders: &Folders,
    nothing: &'a Plan,
) -> Setup<'a> {
    Setup {
        backend: &settings.backend,
        tools: settings.tools.clone(),
        cache: settings.cache.clone(),
        kernel: settings.kernel.clone(),
        image: settings.image.clone(),
        prepared: None,
        cpus: config.cpus.value.get(),
        memory_mib: config.memory.value.mib(),
        ports: ports(config)
            .into_iter()
            .map(|(vm, (_, exclusive))| Wanted { vm, exclusive })
            .collect(),
        // Only the session needs these.
        newcomer: None,
        nested: false,
        translator: None,
        command: Vec::new(),
        current: folders.current.clone(),
        plan: nothing,
        question: None,
        caches: None,
    }
}

/// Tells the user what they may not expect.
fn mention(folders: &Folders) {
    // Otherwise the user could expect another folder, or a smaller one.
    if folders.project != folders.current
        || env::var_os("PWD").is_some_and(|path| path != *folders.current)
    {
        notice(format!("the project is {}", folders.project.display()));
    }
    for message in mentions(folders) {
        notice(message);
    }
}

/// What the user may not expect of these folders and of the network.
fn mentions(folders: &Folders) -> Vec<String> {
    let proxy = proxy(env::vars_os()).map(|name| {
        format!("{name} is not used. Connections from the VM are made directly by this computer")
    });
    folders.warnings.iter().cloned().chain(proxy).collect()
}

/// A variable that tells programs on the host to use a proxy. The VM cannot get it, because its own
/// proxy is hotdesk.
fn proxy(environment: impl Iterator<Item = (OsString, OsString)>) -> Option<String> {
    environment
        .filter(|(_, value)| !value.is_empty())
        .filter_map(|(name, _)| name.into_string().ok())
        .find(|name| {
            ["ALL_PROXY", "HTTPS_PROXY", "HTTP_PROXY"]
                .iter()
                .any(|proxy| name.eq_ignore_ascii_case(proxy))
        })
}

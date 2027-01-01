//! The start of a session, from the settings to the VM, and what comes after its end.
//!
//! `doctor` runs the same checks without starting anything. Whoever adds something that can stop a start has to add it
//! there, too.

use std::{
    collections::BTreeMap,
    env,
    ffi::OsString,
    path::{Path, PathBuf},
    thread::{self, JoinHandle},
};

use anyhow::{Context, Result, ensure};
use hotdesk_config::{Config, Port, Refresh};
use hotdesk_folders::{Added, Folders, Request};
use hotdesk_notice::notice;
use hotdesk_rules::Rule;
use hotdesk_running::Newcomer;
use hotdesk_session::{DiskGone, Outcome, Paste, Question, Reach, Setup, Signals, UserSession};
use hotdesk_vm::Backend;
use tracing::{info, warn};

use crate::{
    accept, agent,
    agent_state::{self, AgentState, unless_dev_shell},
    caches,
    cli::{Cli, Program, SHELL},
    configuration::Configuration,
    dev_shell::{self, Wish},
    editor,
    extensions::{self, extensions},
    inputs::{Inputs, Planned, git},
    known_agents::{Login, facts, with_open_sandbox},
    projects, return_memory,
    settings::{self, Settings},
    system,
};

/// Runs a command in a VM.
pub fn run(cli: &Cli, program: &Program, settings: &Settings) -> Result<Outcome> {
    let configuration = accepted_configuration(cli, settings)?;
    let config = &configuration.config;
    let (is_agent, command) = agent::command(configuration.built_in, program);
    let folders = folders(&configuration, &configuration.added, true, settings)?;
    check_unchanged(&configuration.project().folder, &folders.project)?;
    mention_first(&configuration, settings, &folders);
    agent::check(&configuration)?;
    // A dev shell can take minutes. Find out before that whether the rest is possible.
    let state = agent_state(&configuration, settings, &folders)?;
    let state = state.as_ref();
    let state_folder = state.and_then(AgentState::writable);
    let allowed = configuration.check_out_of_reach(&folders, state_folder)?;
    // Before this, nothing of the project may reach a VM.
    projects::check(&configuration, settings, &folders)?;
    state.map_or(Ok(()), AgentState::create)?;
    let builds = caches::Builds::open(settings, &folders);
    let builds_folder = builds.as_ref().map(|builds| builds.folder.clone());
    let extensions = extensions(config, &settings.backend, builds_folder)?;
    let inputs = inputs(config, settings, &folders, state, extensions.rules)?;
    let cache_disks = caches::Disks::new(settings, &folders, configuration.profile_name());

    let newcomer = newcomer(cli, &folders, settings)?;
    let signals = Signals::register()?;
    let setup = setup(&configuration, settings)?;
    let remember = |answer: &[u8]| inputs.trust.remember(answer);
    let mut wish = Wish {
        choice: &configuration.dev_shell,
        refresh: cli.refresh_dev_shell,
        is_manual: config.dev_shell_refresh.value == Refresh::Manual,
        project: &folders.project,
        nix: &extensions::nix(config, None),
        check: &|folder| folders.usable(folder, state_folder),
    };
    if is_agent && !dev_shell::is_expected(&wish, settings) {
        inputs.check_login()?;
    }
    // Until the end, nobody can delete it.
    let _state = inputs.open_state()?;
    loop {
        let system = system::disk(&configuration, settings);
        let newcomer = newcomer
            .clone()
            .with_system(system::id(settings, system.as_deref()));
        let setup = setup.clone().with_system(system);
        let agent = match agent::get(&configuration, settings, &signals, !is_agent)? {
            Ok(agent) => agent,
            Err(signal) => return Ok(Outcome::Stopped(signal)),
        };
        let shell = match dev_shell::get(&wish, settings, &setup, &signals)? {
            Ok(shell) => shell,
            Err(signal) => return Ok(Outcome::Stopped(signal)),
        };
        let disk = shell.disk;
        let installed = [shell.rules, agent.rules].concat();
        let planned = inputs.plan(&shell.programs, &installed)?;
        let warnings = planned.uncertain_warnings.iter().chain(&planned.warnings);
        warnings.for_each(notice);
        check_login(&planned.login, is_agent, disk.is_some())?;
        let command = if is_agent {
            start_of_agent(&command, &planned, &folders, config, disk.is_some())
        } else {
            command.clone()
        };
        // In a shell, nobody knows whether the agent has asked the user.
        let question = planned.trust_question.filter(|_| is_agent);
        let shortcut = is_agent.then(|| facts(configuration.built_in).shortcut);
        let tidying = tidy(&configuration, settings);
        let result = hotdesk_session::run(
            &setup,
            &UserSession {
                newcomer,
                command,
                current: folders.current.clone(),
                plan: &planned.plan,
                shared_variables: planned.shared_variables,
                programs: disk.into_iter().chain(agent.programs).collect(),
                nested: extensions.nested,
                translator: extensions.translator,
                ports: ports(config).into_keys().collect(),
                paste: paste(config, settings, allowed.clone()),
                editor: editor::editing(config, shortcut, settings),
                question: question.as_deref().map(|script| Question {
                    script,
                    answer: &remember,
                }),
                caches: hotdesk_session::Caches {
                    open: &|kept, disk| cache_disks.open(kept, disk),
                    keep: &|kept, disk| cache_disks.keep(kept, disk),
                },
            },
            &signals,
        );
        if signals.is_over() {
            return result;
        }
        finish_tidying(tidying);
        if !matches!(&result, Err(error) if error.is::<DiskGone>()) {
            shrink(settings, &folders, builds.as_ref(), &signals);
            return unless_stopped(result, &signals);
        }
        // Another hotdesk has cleaned up at the wrong moment.
        wish.refresh = false;
    }
}

/// Finds out whether the VM can get everything else that the user wants, and mentions what is unusual about Git.
fn inputs<'a>(
    config: &'a Config,
    settings: &'a Settings,
    folders: &'a Folders,
    state: Option<&'a AgentState>,
    extensions: Vec<Rule>,
) -> Result<Inputs<'a>> {
    let git = git(config, settings, folders, state)?;
    git.warnings.iter().for_each(notice);
    Inputs::new(config, settings, folders, state, git.rules, extensions)
}

/// The complete command that starts the agent. Tells the user what does not work with it.
fn start_of_agent(
    command: &[OsString],
    planned: &Planned,
    folders: &Folders,
    config: &Config,
    has_dev_shell: bool,
) -> Vec<OsString> {
    let (command, warnings) = with_open_sandbox(
        command,
        &planned.login,
        &planned.plan,
        &folders.current,
        config.docker.enable.value,
    );
    warnings.iter().for_each(notice);
    if has_dev_shell {
        hotdesk_dev_shell::inside(command)
    } else {
        command
    }
}

/// What the user should know, whatever happens next
fn mention_first(configuration: &Configuration, settings: &Settings, folders: &Folders) {
    mention(folders);
    let notices = configuration.notices(&|name| env::var_os(name));
    notices.iter().for_each(notice);
    system::warn(configuration, settings);
}

/// A signal during the last steps counts like one before them.
fn unless_stopped(result: Result<Outcome>, signals: &Signals) -> Result<Outcome> {
    match (result, signals.stop()) {
        (Ok(_), Some(signal)) => Ok(Outcome::Stopped(signal)),
        (result, _) => result,
    }
}

/// Fails if the project is no longer the folder in the question about its files. The user may have thought about that for
/// long, another session can write to the project, and what was accepted is only about that folder.
fn check_unchanged(asked: &Path, project: &Path) -> Result<()> {
    ensure!(
        project == asked,
        "the project has changed while hotdesk was starting: it was {}, and is {} now. No session was started. If you \
         do not know why, check whether one of them was moved, or has lost or got a .git",
        asked.display(),
        project.display()
    );
    Ok(())
}

/// Asks the user about the files of the project if they are new. No setting in them has any effect before that.
fn accepted_configuration(cli: &Cli, settings: &Settings) -> Result<Configuration> {
    let home = &settings.home;
    // Nothing would be remembered for a folder in which no session starts anyway.
    let current = env::current_dir().context("cannot use the current folder")?;
    hotdesk_folders::check_current(&current, home)?;
    // If Git still knows how to repair the folder, that is better advice than what follows from the files or the
    // answers of the larger project.
    hotdesk_folders::check_git(&current, home, &settings.git)?;
    let configuration = Configuration::load(cli, home)?;
    let is_accepted = cli.accept_project_files;
    accept::check(&configuration, is_accepted, &settings.state, home)?;
    Ok(configuration)
}

/// Deletes what later sessions of this project do not need.
fn shrink(
    settings: &Settings,
    folders: &Folders,
    builds: Option<&caches::Builds>,
    signals: &Signals,
) {
    caches::remove_old_worktrees(settings, folders);
    if let Some(builds) = builds {
        builds.shrink(signals);
    }
}

/// Looks for new versions of the agent and of the VM's system, and deletes what is no longer needed. The start does not
/// wait for this.
fn tidy(configuration: &Configuration, settings: &Settings) -> JoinHandle<Result<()>> {
    let agent = agent::update(configuration, settings);
    let system = system::update_in_background(configuration, settings);
    let (cache, image) = (settings.cache.clone(), settings.image.clone());
    let resize2fs = settings.tools.resize2fs.clone();
    let log = settings::log(&settings.state);
    thread::spawn(move || {
        // One failure does not keep the others from their work.
        agent
            .and(system)
            .and(dev_shell::clean(&cache))
            .and(agent::clean(&cache))
            .and(hotdesk_system::clean(&cache))
            .and(hotdesk_session::template(&cache, &image, &resize2fs).clean())
            .and(clean_log(&cache, &log))
    })
}

/// A session can run for longer than its log would stay without it.
fn clean_log(cache: &Path, log: &Path) -> Result<()> {
    let running = hotdesk_session::running(cache).sessions.into_iter();
    let in_use: Vec<_> = running.filter_map(|one| one.session.log).collect();
    hotdesk_log_files::clean(log, &in_use)
}

/// Waits for it. A failure does not affect the session.
fn finish_tidying(tidying: JoinHandle<Result<()>>) {
    if let Ok(Err(error)) = tidying.join() {
        warn!("cannot update or delete something: {error:#}");
        notice(format!(
            "cannot update agents and the VM's system, or delete what is old: {error:#}"
        ));
    }
}

/// Where the agent's state is, if there is a profile. Mentions what the user may not expect.
fn agent_state(
    configuration: &Configuration,
    settings: &Settings,
    folders: &Folders,
) -> Result<Option<AgentState>> {
    let state = AgentState::find(configuration, settings, folders)?;
    if let Some(warning) = state.as_ref().and_then(|state| state.warning.as_ref()) {
        notice(warning);
    }
    Ok(state)
}

/// Fails if the agent would end at once because of its login. A shell can be useful without that.
fn check_login(login: &Login, is_agent: bool, has_dev_shell: bool) -> Result<()> {
    match login.check() {
        Err(error) if has_dev_shell => notice(unless_dev_shell(&error)),
        Err(error) if is_agent => return Err(error),
        Err(error) => notice(format!("the agent cannot start in this shell: {error:#}")),
        Ok(()) => {}
    }
    Ok(())
}

/// The ports in the configuration, each with one of its names. Several can have the same number.
pub fn ports(config: &Config) -> BTreeMap<u16, &str> {
    let mut ports = BTreeMap::new();
    for (name, Port { port }, _) in config.ports.active() {
        ports.entry(port.get()).or_insert(name);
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
        system: String::new(),
        log: Some(hotdesk_log::name_session),
    };
    let others = hotdesk_session::running(&settings.cache).sessions;
    let others: Vec<_> = others.into_iter().map(|other| other.session).collect();
    // Without a choice of the user, it can still change until the VM starts.
    let name = newcomer.choose_name(&others)?;
    hotdesk_log::begin_session(&name, &newcomer.project);
    info!(
        "hotdesk {} starts '{}'",
        env!("CARGO_PKG_VERSION"),
        newcomer.runs
    );
    Ok(newcomer)
}

/// Everything of the host that the session sees, except for what belongs to the agent. `added` are the folders besides
/// the project. If `has_project` is false, the current folder does not matter, and the result is only good for checks.
pub fn folders(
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
        states: &agent_state::all(configuration, &settings.home),
        own_states: &settings.states(),
    };
    let mut folders = if has_project {
        hotdesk_folders::find(&request, &settings.git)
    } else {
        hotdesk_folders::find_without_project(&request, &settings.git)
    }?;
    // Most projects have none, and need no answer.
    if folders.has_other_worktrees() && settings.backend.check_groups().is_err() {
        folders.share_worktrees_apart();
    }
    Ok(folders)
}

/// What the VM of the session and the one that prepares its dev shell have in common.
fn setup<'a>(configuration: &Configuration, settings: &'a Settings) -> Result<Setup<'a>> {
    let config = &configuration.config;
    Ok(Setup {
        backend: &settings.backend,
        tools: settings.tools.clone(),
        cache: settings.cache.clone(),
        kernel: settings.kernel.clone(),
        image: settings.image.clone(),
        system: None,
        reach: Reach::Everything,
        cpus: config.cpus.value.get(),
        memory_mib: config.memory.value.mib(),
        return_memory: return_memory::is_on(&configuration.return_memory, &settings.backend)?,
    })
}

/// `allowed` are the folders whose files need no question. Nothing if the user does not want it, or if this computer cannot
/// do it.
fn paste(config: &Config, settings: &Settings, allowed: Vec<PathBuf>) -> Option<Paste> {
    let clipboard = settings.clipboard.clone();
    let clipboard = clipboard.filter(|_| config.paste.enable.value)?;
    Some(Paste {
        clipboard,
        allowed,
        delay: config.dialogs.delay.value.duration(),
    })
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
pub fn mentions(folders: &Folders) -> Vec<String> {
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

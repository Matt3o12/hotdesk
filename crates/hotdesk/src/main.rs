mod caches;
mod cli;
mod configuration;
mod dev_shell;
mod settings;
mod trust;

use std::{
    env, ffi::OsString, fs, os::unix::ffi::OsStrExt, path::PathBuf, process::ExitCode, thread,
};

use anyhow::{Context, Result, ensure};
use clap::Parser;
use hotdesk_config::Config;
use hotdesk_folders::{Folders, Request};
use hotdesk_notice::notice;
use hotdesk_rules::{Plan, Rule};
use hotdesk_session::{DiskGone, Outcome, Question, Setup, Signals};
use hotdesk_vfkit::Vfkit;
use signal_hook::low_level::emulate_default_handler;

use crate::{
    cli::{CacheAction, Cli, Task},
    configuration::Configuration,
    dev_shell::{DevShell, Wish},
    settings::Settings,
    trust::Trust,
};

fn main() -> ExitCode {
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
    ensure!(
        cfg!(target_os = "macos"),
        "hotdesk cannot start VMs on this system yet, only on macOS"
    );
    let task = cli.task()?;
    let settings = Settings::from_environment()?;
    match task {
        Task::Run(command) => return run(cli, &command, &settings),
        Task::Cache(None) => caches::list(&settings)?,
        Task::Cache(Some(CacheAction::Delete { folder })) => {
            caches::delete(&settings, folder.as_deref())?;
        }
    }
    Ok(Outcome::Exited(0))
}

/// Runs a command in a VM.
fn run(cli: &Cli, command: &[OsString], settings: &Settings) -> Result<Outcome> {
    let configuration = Configuration::load(cli, &settings.home)?;
    let config = &configuration.config;
    let folders = folders(&configuration, settings)?;
    // A dev shell can take minutes. Find out before that whether the rest is possible.
    let state = claude_state(cli, settings, &folders)?;
    configuration.check_out_of_reach(&folders, &state.folder)?;
    let git = hotdesk_git::rules(
        &settings.git,
        &folders.repositories,
        config.git.copy_ignore.value,
    )
    .context("cannot find out who you are for Git")?;
    let caches = caches::rules(config, &folders, &git)?;
    let cache_disk = caches::Disk::new(settings, &folders);

    let signals = Signals::register()?;
    let backend = Vfkit::new(settings.vfkit.clone());
    let nothing = Plan::new(Vec::new())?;
    let setup = setup(config, settings, &folders, &backend, &nothing);
    let trust = Trust::new(settings, &folders);
    let remember = |answer: &[u8]| trust.remember(answer);
    let mut wish = Wish {
        choice: &configuration.dev_shell,
        refresh: cli.refresh_dev_shell,
        project: &folders.project,
        check: &|folder| {
            hotdesk_folders::check_links(folder, &folders.rules)?;
            hotdesk_folders::check(folder, &settings.home, &settings.own())
        },
    };
    loop {
        let shell = dev_shell::get(&wish, &settings.home, &settings.git, &setup, &signals)?;
        let (disk, programs) = match shell {
            DevShell::Plain => (None, Vec::new()),
            DevShell::Ready { disk, programs } => (Some(disk), programs),
            DevShell::Stopped(signal) => return Ok(Outcome::Stopped(signal)),
        };
        let claude = claude(
            settings,
            &folders,
            &state,
            &programs,
            &caches,
            &trust.known(),
        )?;
        let plan = Plan::new(
            [
                folders.rules.clone(),
                git.clone(),
                claude.rules,
                terminal(),
                caches.clone(),
            ]
            .concat(),
        )?;
        // In a shell, nobody knows whether Claude has asked the user.
        let question = claude.trust_question.filter(|_| cli.starts_agent());
        if !plan.left_out.is_empty() {
            notice(format!(
                "{} other worktrees cannot be read in the VM, because there are too many",
                plan.left_out.len()
            ));
        }

        // The start does not wait for this.
        let cache = settings.cache.clone();
        let cleaning = thread::spawn(move || dev_shell::clean(&cache));
        let command = if disk.is_some() && cli.starts_agent() {
            hotdesk_dev_shell::inside(command.to_vec())
        } else {
            command.to_vec()
        };
        let result = hotdesk_session::run(
            &Setup {
                prepared: disk,
                command,
                plan: &plan,
                question: question.as_deref().map(|script| Question {
                    script,
                    answer: &remember,
                }),
                caches: Some(hotdesk_session::Caches {
                    open: &|disk| cache_disk.open(disk),
                    keep: &|disk| cache_disk.keep(disk),
                }),
                ..setup.clone()
            },
            &signals,
        );
        if let Ok(Err(error)) = cleaning.join() {
            // This does not affect the session.
            notice(format!("cannot delete old dev shells: {error:#}"));
        }
        if !matches!(&result, Err(error) if error.is::<DiskGone>()) {
            return result;
        }
        // Another hotdesk has cleaned up at the wrong moment.
        wish.refresh = false;
    }
}

/// Everything of the host that the session sees, except for what belongs to the agent.
fn folders(configuration: &Configuration, settings: &Settings) -> Result<Folders> {
    let folders = hotdesk_folders::find(
        &Request {
            current: &env::current_dir().context("cannot use the current folder")?,
            added: &configuration.added,
            other_worktrees: configuration.config.git.other_worktrees.value,
            home: &settings.home,
            own: &settings.own(),
        },
        &settings.git,
    )?;
    for own in settings.own() {
        hotdesk_folders::check_links(own, &folders.rules)
            .context("cannot use the folder for hotdesk's own data")?;
    }
    mention(&folders);
    Ok(folders)
}

/// What all VMs have in common.
fn setup<'a>(
    config: &Config,
    settings: &Settings,
    folders: &Folders,
    backend: &'a Vfkit,
    nothing: &'a Plan,
) -> Setup<'a> {
    Setup {
        backend,
        tools: settings.tools.clone(),
        cache: settings.cache.clone(),
        kernel: settings.kernel.clone(),
        image: settings.image.clone(),
        prepared: None,
        cpus: config.cpus.value.get(),
        memory_mib: config.memory.value.mib(),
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
    for warning in &folders.warnings {
        notice(warning);
    }
    if let Some(name) = proxy(env::vars_os()) {
        notice(format!(
            "{name} is not used. Connections from the VM are made directly by this computer"
        ));
    }
}

/// Claude's state folder, and the same without links
struct ClaudeState {
    state: hotdesk_claude::State,
    folder: PathBuf,
}

/// Creates the folder if it is missing and an agent needs it.
fn claude_state(cli: &Cli, settings: &Settings, folders: &Folders) -> Result<ClaudeState> {
    let state = hotdesk_claude::State::locate(&settings.home)?;
    hotdesk_folders::check_links(&state.folder, &folders.rules)
        .context("cannot use the folder with Claude's state")?;
    let folder = hotdesk_folders::check(&state.folder, &settings.home, &settings.own())
        .context("cannot use the folder with Claude's state")?;
    if folder != state.folder {
        notice(format!(
            "Claude's state in {} is {} in reality",
            state.folder.display(),
            folder.display()
        ));
    }
    if cli.starts_agent() && hotdesk_claude::create(&folder)? {
        notice(format!("created {} for Claude's state", folder.display()));
    }
    Ok(ClaudeState { state, folder })
}

/// Also for a shell, which has the same environment as an agent. `programs` are those of the dev shell,
/// and come before others with the same name.
fn claude(
    settings: &Settings,
    folders: &Folders,
    ClaudeState { state, folder }: &ClaudeState,
    programs: &[String],
    caches: &[Rule],
    trust: &hotdesk_claude::Trust,
) -> Result<hotdesk_claude::Section> {
    let mut visible: Vec<_> = folders
        .rules
        .iter()
        .filter_map(|rule| match rule {
            Rule::Mount(mount) => Some(mount.source.clone()),
            _ => None,
        })
        .collect();
    visible.push(folder.clone());
    let caches: Vec<_> = caches
        .iter()
        .filter_map(|rule| match rule {
            Rule::Cache(cache) => Some(cache.target.clone()),
            _ => None,
        })
        .collect();
    let home = fs::canonicalize(&settings.home).unwrap_or_else(|_| settings.home.clone());
    // An image from somewhere else may not have this list.
    let of_image = fs::read_to_string(settings.image.join("programs")).unwrap_or_default();
    let programs = format!("{}\n{of_image}", programs.join("\n"));
    let section = hotdesk_claude::rules(
        state,
        &hotdesk_claude::Host {
            home: &home,
            project: &folders.project,
            state: folder,
            visible: &visible,
            caches: &caches,
            programs: &hotdesk_claude::Programs::new(&programs),
        },
        trust,
        env::vars_os(),
    )?;
    for warning in &section.warnings {
        notice(warning);
    }
    Ok(section)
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

/// Only what a terminal needs. ssh passes on `TERM` itself.
fn terminal() -> Vec<Rule> {
    // The host's language is probably not installed in the VM.
    let mut rules = vec![
        Rule::Variable("LANG".to_owned(), "C.UTF-8".into()),
        Rule::Variable("EDITOR".to_owned(), "vim".into()),
    ];
    if let Some(zone) = time_zone() {
        rules.push(Rule::Variable("TZ".to_owned(), zone));
    }
    if let Some(value) = env::var_os("COLORTERM") {
        rules.push(Rule::Variable("COLORTERM".to_owned(), value));
    }
    rules
}

/// The name of the host's time zone, such as `Europe/Vienna`. The VM has its own data for it.
fn time_zone() -> Option<OsString> {
    if let Some(zone) = env::var_os("TZ").filter(|zone| !zone.is_empty()) {
        return (!zone.as_bytes().contains(&b':') && !zone.as_bytes().starts_with(b"/"))
            .then_some(zone);
    }
    let file = fs::read_link("/etc/localtime").ok()?;
    let mut parts = file.iter().skip_while(|part| *part != "zoneinfo");
    parts.next()?;
    Some(parts.collect::<PathBuf>().into()).filter(|zone: &OsString| !zone.is_empty())
}

mod backend;
mod caches;
mod cli;
mod completion;
mod configuration;
mod dev_shell;
mod files;
mod inputs;
mod projects;
mod question;
mod settings;
mod trust;

use std::{
    env,
    ffi::OsString,
    io::{Write, stdout},
    process::ExitCode,
    thread,
};

use anyhow::{Context, Result};
use clap::Parser;
use hotdesk_config::Config;
use hotdesk_folders::{Folders, Request};
use hotdesk_kvm::Kvm;
use hotdesk_notice::notice;
use hotdesk_rules::Plan;
use hotdesk_session::{DiskGone, Outcome, Question, Setup, Signals};
use hotdesk_vm::Backend;
use signal_hook::low_level::emulate_default_handler;

use crate::{
    cli::{CacheAction, Cli, Program, Task},
    configuration::Configuration,
    dev_shell::{DevShell, Wish},
    inputs::{Inputs, claude_state},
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
            let configuration = Configuration::load(cli, &settings::home()?)?;
            stdout().write_all(configuration.show().as_bytes())?;
        }
        Task::Cache(None) => caches::list(&Settings::from_environment()?)?,
        Task::Cache(Some(CacheAction::Delete { folder })) => {
            caches::delete(&Settings::from_environment()?, folder.as_deref())?;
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
    let folders = folders(&configuration, settings)?;
    if !configuration.left_out.is_empty() {
        notice(format!(
            "a shell without a profile does not get {}. '--profile NAME' chooses one",
            configuration.left_out.join(", ")
        ));
    }
    // A dev shell can take minutes. Find out before that whether the rest is possible.
    let state = match configuration.profile {
        Some(_) => Some(claude_state(
            settings,
            &folders,
            configuration.state.as_deref(),
        )?),
        None => None,
    };
    let state = state.as_ref();
    configuration.check_out_of_reach(&folders, state.map(|state| state.folder.as_path()))?;
    // Before this, nothing of the project may reach a VM.
    projects::check(&configuration, settings, &folders)?;
    if let Some(state) = state {
        state.create()?;
    }
    let Kvm {
        nested,
        rules: extensions,
        warning,
    } = hotdesk_kvm::kvm(config.kvm.enable.value, config.kvm.require.value, || {
        settings.backend.check_nesting()
    })?;
    if let Some(warning) = warning {
        notice(warning);
    }
    let inputs = Inputs::new(config, settings, &folders, state, extensions)?;
    let cache_disk = caches::Disk::new(settings, &folders);

    let signals = Signals::register()?;
    let nothing = Plan::new(Vec::new())?;
    let setup = setup(config, settings, &folders, &nothing);
    let remember = |answer: &[u8]| inputs.trust.remember(answer);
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
        let (plan, question) = inputs.plan(&programs)?;
        // In a shell, nobody knows whether Claude has asked the user.
        let question = question.filter(|_| *is_agent);
        if !plan.left_out.is_empty() {
            notice(format!(
                "{} other worktrees cannot be read in the VM, because there are too many",
                plan.left_out.len()
            ));
        }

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
                prepared: disk,
                nested,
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
        // Only the session needs it.
        nested: false,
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

//! The command: understands what the user wants, asks the other crates, and shows the result.
//!
//! [`cli`] describes the command line. [`start()`] below calls the one function that belongs to the command, which is in a file
//! with the same name for most of them.
//!
//! The way to a session is [`start::run`], from top to bottom:
//!
//! 1. [`configuration`] combines the settings of all sources, and [`accept`] asks about those of the project.
//! 2. `hotdesk-folders` decides which folders the VM gets, and [`agent_state`] where the agent keeps its state.
//!    [`projects`] says whether the profile may start here.
//! 3. [`inputs`] collects everything else from the host, and [`extensions`] what they need. Mistakes show here, before
//!    anything takes long.
//! 4. [`system`], [`agent`] and [`dev_shell`] find or create the disks with programs.
//! 5. All of this becomes one `hotdesk_rules::Plan`, and `hotdesk_session::run` starts the VM with it.
//!
//! [`doctor`] does the same checks in the same order, but goes on after a mistake and starts nothing. What differs between
//! the agents is in [`known_agents`].

mod accept;
mod agent;
mod agent_state;
mod caches;
mod cli;
mod completion;
mod configuration;
mod date;
mod dev_shell;
mod doctor;
mod editor;
mod exec;
mod extensions;
mod files;
mod forward;
mod inherited;
mod inputs;
mod known_agents;
mod list;
mod log;
mod owners;
mod project_files;
mod projects;
mod question;
mod return_memory;
mod sessions;
mod settings;
mod start;
mod states;
mod storage;
mod system;
mod table;
mod trust;
mod update;
mod version;

use std::process::ExitCode;

use anyhow::{Error, Result};
use hotdesk_session::Outcome;
use signal_hook::low_level::emulate_default_handler;
use tracing::info;

use crate::{
    cli::{Cli, Program, Task},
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
    inherited::keep_to_ourselves();
    let cli = Cli::from_command_line();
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
    let task = cli.task()?;
    let home = settings::home()?;
    hotdesk_log::start(settings::log(&hotdesk_places::state(&home)?))?;
    match task {
        Task::Start(words) => {
            let program = Program::new(words);
            // It can quote a file of the user, so the log does not get it.
            let failed =
                |_: &Error| info!("hotdesk ends with an error, which only the terminal shows");
            return start::run(cli, &program, &Settings::from_environment()?).inspect_err(failed);
        }
        Task::Exec { vm, command } => {
            return exec::command(command, vm.as_deref(), &Settings::from_environment()?);
        }
        // These work without anything that a VM needs.
        Task::Config => configuration::command(cli, &home)?,
        Task::List { json } => list::command(*json, &hotdesk_places::cache(&home)?, &home)?,
        Task::Forward { port, vm } => {
            forward::command(*port, vm.as_deref(), &hotdesk_places::cache(&home)?, &home)?;
        }
        Task::Log { action, view } => return log::command(action.as_ref(), view, &home),
        Task::Storage { action } => {
            storage::command(action.as_ref(), &Settings::from_environment()?)?;
        }
        Task::State { action } => {
            states::command(action.as_ref(), &Settings::from_environment()?)?;
        }
        Task::Projects { action } => {
            projects::command(action.as_ref(), &Settings::from_environment()?)?;
        }
        Task::Update { rollback } => {
            return update::command(*rollback, &Settings::from_environment()?);
        }
        Task::Doctor { config } => {
            let is_healthy = match config {
                Some(file) => doctor::contents(cli, file)?,
                None => doctor::everything(cli, &home)?,
            };
            return Ok(Outcome::Exited(u8::from(!is_healthy)));
        }
    }
    Ok(Outcome::Exited(0))
}

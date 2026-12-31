mod accept;
mod agent;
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
mod list;
mod log;
mod owners;
mod project_files;
mod projects;
mod question;
mod sessions;
mod settings;
mod start;
mod state;
mod states;
mod storage;
mod system;
mod trust;
mod update;
mod version;

use std::{
    io::{Write, stdout},
    process::ExitCode,
};

use anyhow::{Error, Result};
use hotdesk_notice::notice;
use hotdesk_session::Outcome;
use signal_hook::low_level::emulate_default_handler;
use tracing::info;

use crate::{
    cli::{Cli, Task},
    configuration::Configuration,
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
    hotdesk_log::start(settings::log(&hotdesk_places::state(&settings::home()?)?))?;
    match task {
        Task::Run(program) => {
            // It can quote a file of the user, so the log does not get it.
            let failed =
                |_: &Error| info!("hotdesk ends with an error, which only the terminal shows");
            return start::run(cli, &program, &Settings::from_environment()?).inspect_err(failed);
        }
        Task::Exec(command, session) => {
            return exec::command(command, session, &Settings::from_environment()?);
        }
        // This works everywhere, and without anything that a VM needs.
        Task::Config => {
            let home = settings::home()?;
            let configuration = Configuration::load(cli, &home)?;
            let described = accept::Described::new(configuration.project(), &home);
            // The settings are still worth seeing.
            let accepted = described.map_or_else(
                |error| {
                    notice(format!("{error:#}"));
                    None
                },
                |described| described.text,
            );
            let origin =
                dev_shell::origin(&configuration.dev_shell, &hotdesk_places::cache(&home)?);
            let origin = origin.unwrap_or_else(|error| {
                notice(format!("{error:#}"));
                None
            });
            let origin = origin.map(|origin| origin.to_string());
            let shown = configuration.show(accepted.as_deref(), origin.as_deref(), &home)?;
            stdout().write_all(shown.as_bytes())?;
        }
        Task::Storage(action) => storage::command(action, &Settings::from_environment()?)?,
        Task::State(action) => states::command(action, &Settings::from_environment()?)?,
        Task::List { json } => {
            let home = settings::home()?;
            list::command(json, &hotdesk_places::cache(&home)?, &home)?;
        }
        Task::Forward(port, session) => {
            let home = settings::home()?;
            forward::command(port, session, &hotdesk_places::cache(&home)?, &home)?;
        }
        Task::Log(action, view) => return log::command(action, view),
        Task::Doctor(file) => {
            let is_healthy = match file {
                Some(file) => doctor::contents(cli, file)?,
                None => doctor::everything(cli)?,
            };
            return Ok(Outcome::Exited(u8::from(!is_healthy)));
        }
        Task::Update(is_rollback) => {
            return update::command(is_rollback, &Settings::from_environment()?);
        }
        Task::Projects(action) => projects::command(action, &Settings::from_environment()?)?,
    }
    Ok(Outcome::Exited(0))
}

mod cli;
mod settings;

use std::{
    env,
    ffi::OsString,
    io::{Write, stderr},
    process::ExitCode,
};

use anyhow::{Result, ensure};
use clap::Parser;
use hotdesk_session::{Outcome, Setup};
use hotdesk_vfkit::Vfkit;
use signal_hook::low_level::emulate_default_handler;

use crate::{cli::Cli, settings::Settings};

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
            let _ = writeln!(stderr(), "hotdesk: {error:#}");
            ExitCode::FAILURE
        }
    }
}

fn start(cli: &Cli) -> Result<Outcome> {
    ensure!(
        cfg!(target_os = "macos"),
        "hotdesk cannot start VMs on this system yet, only on macOS"
    );
    let command = cli.program()?;
    let settings = Settings::from_environment()?;
    hotdesk_session::run(&Setup {
        backend: &Vfkit::new(settings.vfkit),
        tools: settings.tools,
        cache: settings.cache,
        kernel: settings.kernel,
        image: settings.image,
        cpus: cli.cpus.unwrap_or_else(cli::default_cpus),
        memory_mib: cli.memory.mib(),
        command,
        environment: environment(),
    })
}

/// Only what a terminal needs. ssh passes on `TERM` itself.
fn environment() -> Vec<(String, OsString)> {
    // The host's language is probably not installed in the VM.
    let mut environment = vec![("LANG".to_owned(), "C.UTF-8".into())];
    if let Some(value) = env::var_os("COLORTERM") {
        environment.push(("COLORTERM".to_owned(), value));
    }
    environment
}

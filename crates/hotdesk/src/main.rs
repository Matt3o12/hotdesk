mod cli;
mod settings;

use std::{
    env,
    io::{Write, stderr},
    process::ExitCode,
};

use anyhow::{Context, Result, ensure};
use clap::Parser;
use hotdesk_folders::Request;
use hotdesk_rules::{Plan, Rule};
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
    let folders = hotdesk_folders::find(
        &Request {
            current: &env::current_dir().context("cannot use the current folder")?,
            added: &cli.added(),
            home: &settings.home,
            cache: &settings.cache,
        },
        &settings.git,
    )?;
    // Otherwise the user could expect another folder, or a smaller one.
    if folders.project != folders.current
        || env::var_os("PWD").is_some_and(|path| path != *folders.current)
    {
        notice(&format!("the project is {}", folders.project.display()));
    }
    for warning in &folders.warnings {
        notice(warning);
    }
    let git = hotdesk_git::rules(&settings.git, &folders.repositories)
        .context("cannot find out who you are for Git")?;
    let plan = Plan::new([folders.rules, git, terminal()].concat())?;
    if !plan.left_out.is_empty() {
        notice(&format!(
            "{} other worktrees cannot be read in the VM, because there are too many",
            plan.left_out.len()
        ));
    }

    hotdesk_session::run(&Setup {
        backend: &Vfkit::new(settings.vfkit),
        tools: settings.tools,
        cache: settings.cache,
        kernel: settings.kernel,
        image: settings.image,
        cpus: cli.cpus.unwrap_or_else(cli::default_cpus),
        memory_mib: cli.memory.mib(),
        command,
        current: folders.current,
        plan: &plan,
    })
}

/// Tells the user something while the start goes on.
fn notice(message: &str) {
    let _ = writeln!(stderr(), "hotdesk: {message}");
}

/// Only what a terminal needs. ssh passes on `TERM` itself.
fn terminal() -> Vec<Rule> {
    // The host's language is probably not installed in the VM.
    let mut rules = vec![Rule::Variable("LANG".to_owned(), "C.UTF-8".into())];
    if let Some(value) = env::var_os("COLORTERM") {
        rules.push(Rule::Variable("COLORTERM".to_owned(), value));
    }
    rules
}

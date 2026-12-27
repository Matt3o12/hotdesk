//! Looks for a new version of Claude while a session runs, and installs it for the next one.
//!
//! hotdesk starts this, see `Installer::update_in_background`.

use std::{env, process::ExitCode};

use hotdesk_claude_install::Installer;

fn main() -> ExitCode {
    let Some((installer, channel)) = Installer::from_arguments(env::args_os().skip(1).collect())
    else {
        eprintln!("Only hotdesk can use this program.");
        return ExitCode::from(2);
    };
    match installer.update(channel) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error:#}");
            ExitCode::FAILURE
        }
    }
}

//! Updates the system for VMs while a session runs, for later ones. It goes on after the session.
//!
//! hotdesk starts this once a day.

use std::{env, process::ExitCode};

use hotdesk_session::Signals;
use hotdesk_system::Cause;
use hotdesk_update_system::Updater;

fn main() -> ExitCode {
    let Some(updater) = Updater::from_arguments(env::args_os().skip(1).collect()) else {
        eprintln!("Only hotdesk can use this program.");
        return ExitCode::from(2);
    };
    match Signals::register().and_then(|signals| updater.update(Cause::Daily, &signals)) {
        Ok(_) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error:#}");
            ExitCode::FAILURE
        }
    }
}

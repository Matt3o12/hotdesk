//! Looks for a new version of an agent while a session runs, and installs it for the next one.
//!
//! hotdesk starts this, see `Installer::update_in_background`.

use std::{env, ffi::OsString, process::ExitCode};

use hotdesk_agent_install::from_arguments;
use hotdesk_release::Releases;
use tracing::warn;

fn main() -> ExitCode {
    let Some((installer, channel)) = from_arguments(env::args_os().skip(1).collect(), vendor)
    else {
        eprintln!("Only hotdesk can use this program.");
        return ExitCode::from(2);
    };
    match hotdesk_log::start_in_background().and_then(|()| installer.update(channel)) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            warn!("cannot update an agent: {error:#}");
            eprintln!("{error:#}");
            ExitCode::FAILURE
        }
    }
}

/// The vendor with this name, see [`Releases::source`]
fn vendor(source: &str, arguments: Vec<OsString>) -> Option<Box<dyn Releases>> {
    match source {
        "claude" => Some(Box::new(hotdesk_claude_release::Vendor::from_arguments(
            arguments,
        )?)),
        "antigravity" => Some(Box::new(
            hotdesk_antigravity_release::Vendor::from_arguments(arguments)?,
        )),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_agent_is_found_by_its_name() {
        for (source, count) in [("claude", 5), ("antigravity", 3)] {
            let arguments = vec![OsString::from("a"); count];
            let vendor = vendor(source, arguments.clone()).unwrap();
            assert_eq!(vendor.source(), source);
            assert_eq!(vendor.arguments(), arguments);
        }
        assert!(vendor("other", Vec::new()).is_none());
    }
}

//! The command that shows the settings for a session here, and where each one comes from.

use std::{
    io::{Write, stdout},
    path::Path,
};

use anyhow::Result;
use hotdesk_notice::notice;

use crate::{accept::Described, cli::Cli, configuration::Configuration, dev_shell::origin};

/// Works everywhere, and without anything that a VM needs.
pub fn command(cli: &Cli, home: &Path) -> Result<()> {
    let configuration = Configuration::load(cli, home)?;
    let accepted = Described::new(configuration.project(), home).map(|described| described.text);
    let accepted = or_nothing(accepted);
    let origin = or_nothing(origin(
        &configuration.dev_shell,
        &hotdesk_places::cache(home)?,
    ));
    let origin = origin.map(|origin| origin.to_string());
    let shown = configuration.show(accepted.as_deref(), origin.as_deref(), home)?;
    stdout().write_all(shown.as_bytes())?;
    Ok(())
}

/// Mentions a mistake. The settings are still worth seeing.
fn or_nothing<T>(result: Result<Option<T>>) -> Option<T> {
    result.unwrap_or_else(|error| {
        notice(format!("{error:#}"));
        None
    })
}

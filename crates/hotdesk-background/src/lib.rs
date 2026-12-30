//! Starts programs that go on after hotdesk, such as an update.

use std::{
    os::unix::process::CommandExt,
    process::{Command, Stdio},
    thread,
};

use anyhow::{Context, Result};
use tracing::info;

/// Starts a program that has nothing to do with the terminal, and goes on after the session. It can write to the log.
pub fn run_in_background(mut command: Command) -> Result<()> {
    hotdesk_log::pass_on(&mut command);
    let program = command.get_program().display().to_string();
    info!("starting {program} in the background");
    let mut child = command
        .current_dir("/")
        .process_group(0)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .with_context(|| format!("cannot run {program}"))?;
    // Only for a session that takes longer. Nobody waits for this thread.
    thread::spawn(move || child.wait());
    Ok(())
}

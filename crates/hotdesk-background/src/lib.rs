//! Starts programs that go on after hotdesk, such as an update.

use std::{
    os::unix::process::CommandExt,
    process::{Command, Stdio},
    thread,
};

use anyhow::{Context, Result};

/// Starts a program that has nothing to do with the terminal, and goes on after the session.
pub fn run_in_background(mut command: Command) -> Result<()> {
    let mut child = command
        .current_dir("/")
        .process_group(0)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .with_context(|| format!("cannot run {}", command.get_program().display()))?;
    // Only for a session that takes longer. Nobody waits for this thread.
    thread::spawn(move || child.wait());
    Ok(())
}

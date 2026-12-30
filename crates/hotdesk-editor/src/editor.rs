//! Runs the user's editor in their terminal.

use std::{
    io::{Write, stdin, stdout},
    os::unix::process::{CommandExt, ExitStatusExt},
    path::Path,
    process::{Command, ExitStatus},
    ptr,
    thread::sleep,
    time::Duration,
};

use anyhow::{Context, Result, bail};
use rustix::{
    process::{Pid, Signal, WaitOptions, getpgrp, kill_process_group, waitpid},
    termios::tcsetpgrp,
};

/// How a shell says that there is no such command
const MISSING: i32 = 127;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ended {
    Success,
    Failed,
    /// There is no such command.
    Missing,
}

/// Returns when the command has ended. The terminal has to belong to this process, and does so again afterwards.
pub fn run(command: &str, file: &Path, folder: &Path) -> Ended {
    // Editors in the terminal draw over it.
    let _ = write!(
        stdout(),
        "hotdesk is waiting for your editor. The program in the VM goes on when you close the file.\r\n\
         Ctrl+C stops waiting.\r\n"
    );
    let _ = stdout().flush();
    match start(command, file, folder) {
        Ok(status) if status.success() => Ended::Success,
        Ok(status) if status.code() == Some(MISSING) => Ended::Missing,
        _ => Ended::Failed,
    }
}

/// The same way as Git
fn start(command: &str, file: &Path, folder: &Path) -> Result<ExitStatus> {
    let child = Command::new("/bin/sh")
        .arg("-c")
        // The path is an argument, so nothing in it is a part of the command.
        .arg(format!("{command} \"$@\""))
        .arg(command)
        .arg(file)
        .current_dir(folder)
        // Then, Ctrl+C only reaches the editor.
        .process_group(0)
        .spawn()?;
    let editor = i32::try_from(child.id()).ok().and_then(Pid::from_raw);
    let editor = editor.context("the process has no ID")?;
    // While the terminal belongs to the editor, this process could not take it back without being stopped.
    let _blocked = Blocked::new();
    let has_terminal = tcsetpgrp(stdin(), editor).is_ok();
    let status = wait(editor, has_terminal);
    let _ = tcsetpgrp(stdin(), getpgrp());
    status
}

/// Nobody could continue an editor that is stopped, for example with Ctrl+Z. It is also stopped if it uses the terminal
/// before that belongs to it.
fn wait(editor: Pid, has_terminal: bool) -> Result<ExitStatus> {
    loop {
        let Some((_, status)) = waitpid(Some(editor), WaitOptions::UNTRACED)? else {
            continue;
        };
        if !status.stopped() {
            return Ok(ExitStatus::from_raw(status.as_raw()));
        }
        if !has_terminal {
            let _ = kill_process_group(editor, Signal::KILL);
            waitpid(Some(editor), WaitOptions::empty())?;
            bail!("the editor cannot use the terminal");
        }
        // Not all the time if it stops again and again
        sleep(Duration::from_millis(20));
        kill_process_group(editor, Signal::CONT)?;
    }
}

/// As long as this exists, this thread may change the terminal while it belongs to somebody else.
struct Blocked(libc::sigset_t);

#[allow(
    unsafe_code,
    reason = "no safe interface changes which signals a thread gets"
)]
impl Blocked {
    fn new() -> Self {
        let mut signals = std::mem::MaybeUninit::<libc::sigset_t>::uninit();
        let mut before = std::mem::MaybeUninit::<libc::sigset_t>::uninit();
        // SAFETY: Both are places of the right type. The first call fills one of them completely before it is used, and the
        // last call the other one, because it cannot fail with a valid first argument.
        unsafe {
            libc::sigemptyset(signals.as_mut_ptr());
            libc::sigaddset(signals.as_mut_ptr(), libc::SIGTTOU);
            libc::sigemptyset(before.as_mut_ptr());
            libc::pthread_sigmask(libc::SIG_BLOCK, signals.as_ptr(), before.as_mut_ptr());
            Self(before.assume_init())
        }
    }
}

#[allow(
    unsafe_code,
    reason = "no safe interface changes which signals a thread gets"
)]
impl Drop for Blocked {
    fn drop(&mut self) {
        // SAFETY: The set is valid, and nobody wants to know the current one.
        unsafe {
            libc::pthread_sigmask(libc::SIG_SETMASK, &raw const self.0, ptr::null_mut());
        }
    }
}

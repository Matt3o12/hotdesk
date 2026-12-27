//! Lets the user paste images and files with Ctrl+V, which a terminal cannot do by itself.
//!
//! The key is the only trigger, so nothing in the VM can ask for the clipboard. For that, all of the user's input goes
//! through here: ssh reads from a terminal of its own, while its output still goes to the user's terminal directly.

mod delivery;
#[cfg(test)]
mod integration;
mod keys;
mod name;
mod process;
mod pump;

use std::{
    ffi::OsStr,
    io::{PipeWriter, pipe, stdin},
    os::fd::OwnedFd,
    path::{Path, PathBuf},
    process::Command,
    sync::mpsc::{Sender, channel},
    thread::{Builder, JoinHandle},
    time::Duration,
};

use anyhow::Result;
use rustix::{
    fs::{Mode, OFlags, fcntl_setfl, open},
    io::{FdFlags, fcntl_setfd},
    process::Pid,
    pty::{OpenptFlags, grantpt, openpt, ptsname, unlockpt},
    termios::{OptionalActions, tcgetattr, tcgetwinsize, tcsetattr, tcsetwinsize},
};
use signal_hook::{SigId, consts::SIGWINCH, low_level};

use crate::{delivery::Delivery, pump::Pump};

pub type IsFree = dyn Fn(&Path) -> bool + Send;
pub type Run = dyn Fn(&OsStr) -> Command + Send;

pub struct Setup {
    /// The program `hotdesk-clipboard`
    pub clipboard: PathBuf,
    /// For copies, until they are in the VM. No VM can see it.
    pub folder: PathBuf,
    /// Whether the VM gets this file without a question. The path can come from an agent, which can write to the clipboard
    /// of some terminals. It is asked twice: about the paths in the clipboard, which can contain links and `..`, and need
    /// not exist, and about those that the open files really have. For all other files, the user is asked, and the VM
    /// does not learn what is wrong with them. What is copied is exactly the open files, whatever happens to the paths.
    pub is_free: Box<IsFree>,
    /// How long the question is there before a key counts
    pub delay: Duration,
    /// A command that runs a script for a POSIX shell in the VM, as the user of the program there
    pub run: Box<Run>,
}

/// The terminal that ssh reads from. When this is dropped, nothing reads from the user's terminal any more, whose settings
/// stay as ssh wanted them.
pub struct Input {
    /// ssh's end
    theirs: OwnedFd,
    /// The user's terminal for the output of ssh. It cannot be opened again if it belongs to another user, for example
    /// after `su`. Then nothing can be asked, but everything else works.
    output: Option<OwnedFd>,
    /// If the other end was closed, ssh would lose its input before it ends.
    _ours: OwnedFd,
    ssh: Option<Sender<Pid>>,
    /// Closing it ends the thread.
    stop: Option<PipeWriter>,
    resized: SigId,
    thread: Option<JoinHandle<()>>,
}

impl Input {
    /// The user's terminal has to be standard input. Everything that can fail happens here, before ssh depends on it.
    pub fn new(setup: Setup) -> Result<Self> {
        let ours = openpt(OpenptFlags::RDWR | OpenptFlags::NOCTTY)?;
        fcntl_setfd(&ours, FdFlags::CLOEXEC)?;
        grantpt(&ours)?;
        unlockpt(&ours)?;
        let flags = OFlags::RDWR | OFlags::NOCTTY | OFlags::CLOEXEC;
        let theirs = open(ptsname(&ours, Vec::new())?, flags, Mode::empty())?;
        // ssh tells the VM about both.
        tcsetattr(&theirs, OptionalActions::Now, &tcgetattr(stdin())?)?;
        tcsetwinsize(&theirs, tcgetwinsize(stdin())?)?;
        // If ssh does not read, that must not block the end.
        fcntl_setfl(&ours, OFlags::NONBLOCK)?;

        let output = hotdesk_dialog::output().ok();
        let can_ask = output.is_some();
        let (stopped, stop) = pipe()?;
        let (resized, resize) = pipe()?;
        let (ssh, started) = channel();
        let for_pump = theirs.try_clone()?;
        let for_input = ours.try_clone()?;
        let work = move || {
            // Without ssh, there is nothing to do.
            let Ok(ssh) = started.recv() else { return };
            let pump = Pump {
                ours,
                theirs: for_pump,
                stopped,
                resized,
                ssh,
                can_ask,
            };
            // It only fails if one of the terminals is gone, which ends the session anyway.
            let _ = pump.run(Delivery::new(setup));
        };
        let resized = low_level::pipe::register(SIGWINCH, OwnedFd::from(resize))?;
        let mut input = Self {
            theirs,
            output,
            _ours: for_input,
            ssh: Some(ssh),
            stop: Some(stop),
            resized,
            thread: None,
        };
        input.thread = Some(Builder::new().spawn(work)?);
        Ok(input)
    }

    /// Standard input for ssh, and standard output unless it should use the one of this process. That is the user's
    /// terminal too, but it never blocks ssh, so that a dialog can stop it at any time.
    pub fn for_ssh(&mut self) -> Result<(OwnedFd, Option<OwnedFd>)> {
        Ok((self.theirs.try_clone()?, self.output.take()))
    }

    /// From now on, what the user types goes to ssh, which has this process ID.
    pub fn start(&self, ssh: u32) {
        let ssh = i32::try_from(ssh).ok().and_then(Pid::from_raw);
        if let (Some(sender), Some(ssh)) = (&self.ssh, ssh) {
            // The thread waits for it.
            let _ = sender.send(ssh);
        }
    }
}

impl Input {
    /// Ends a dialog, and stops to read from the user's terminal. ssh can only end by itself after that.
    pub fn stop(&mut self) {
        low_level::unregister(self.resized);
        drop(self.ssh.take());
        drop(self.stop.take());
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

impl Drop for Input {
    fn drop(&mut self) {
        self.stop();
    }
}

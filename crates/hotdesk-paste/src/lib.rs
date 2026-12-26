//! Lets the user paste images and files with Ctrl+V, which a terminal cannot do by itself.
//!
//! The key is the only trigger, so nothing in the VM can ask for the clipboard. For that, all of the user's input goes
//! through here: ssh reads from a terminal of its own, while its output still goes to the user's terminal directly.

mod delivery;
mod keys;
mod name;
mod pump;

use std::{
    ffi::OsStr,
    io::{PipeWriter, pipe, stdin},
    os::fd::OwnedFd,
    path::PathBuf,
    process::Command,
    sync::mpsc::{Sender, channel},
    thread::{Builder, JoinHandle},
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

pub type MayCopy = dyn Fn(&[PathBuf]) -> bool + Send;

pub struct Setup {
    /// The program `hotdesk-clipboard`
    pub clipboard: PathBuf,
    /// For copies, until they are in the VM. No VM can see it.
    pub folder: PathBuf,
    /// Whether the VM may get these files. It is asked twice, and nothing is opened before the first time: that is about
    /// the paths in the clipboard, which can contain links and `..`, and need not exist. The second time, the files are
    /// open, the paths are really theirs, and nothing was read yet. What is copied is exactly them, whatever happens to
    /// the paths. This is the place to ask the user.
    pub may_copy: Box<MayCopy>,
    /// A command that runs a script for a POSIX shell in the VM, as the user of the program there
    pub run: Box<dyn Fn(&OsStr) -> Command + Send>,
}

/// The terminal that ssh reads from. When this is dropped, nothing reads from the user's terminal any more, whose settings
/// stay as ssh wanted them.
pub struct Input {
    /// ssh's end
    theirs: OwnedFd,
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

        let (stopped, stop) = pipe()?;
        let (resized, resize) = pipe()?;
        let (ssh, started) = channel();
        let for_pump = theirs.try_clone()?;
        let work = move || {
            // Without ssh, there is nothing to do.
            let Ok(ssh) = started.recv() else { return };
            let pump = Pump {
                ours,
                theirs: for_pump,
                stopped,
                resized,
                ssh,
            };
            // It only fails if one of the terminals is gone, which ends the session anyway.
            let _ = pump.run(Delivery::new(setup));
        };
        let resized = low_level::pipe::register(SIGWINCH, OwnedFd::from(resize))?;
        let mut input = Self {
            theirs,
            ssh: Some(ssh),
            stop: Some(stop),
            resized,
            thread: None,
        };
        input.thread = Some(Builder::new().spawn(work)?);
        Ok(input)
    }

    /// Standard input for ssh
    pub fn for_ssh(&self) -> Result<OwnedFd> {
        Ok(self.theirs.try_clone()?)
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

impl Drop for Input {
    fn drop(&mut self) {
        low_level::unregister(self.resized);
        drop(self.ssh.take());
        drop(self.stop.take());
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

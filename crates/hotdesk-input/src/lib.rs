//! Passes on what the user types to a program in the VM, and lets hotdesk use the terminal in between.
//!
//! For that, all of the user's input goes through here: ssh reads from a terminal of its own, while its output still goes
//! to the user's terminal directly.

mod keys;
mod pump;

use std::{
    io::{PipeReader, PipeWriter, pipe, stdin},
    os::fd::{BorrowedFd, OwnedFd},
    process::Command,
    sync::{
        Arc,
        atomic::AtomicBool,
        mpsc::{Sender, channel},
    },
    thread::{Builder, JoinHandle},
    time::Instant,
};

use anyhow::Result;
use hotdesk_dialog::{Dialog, Reply};
use hotdesk_suspend::Stops;
use rustix::{
    fs::{Mode, OFlags, fcntl_setfl, open},
    io::{FdFlags, fcntl_setfd},
    process::Pid,
    pty::{OpenptFlags, grantpt, openpt, ptsname, unlockpt},
    termios::{OptionalActions, tcgetattr, tcgetwinsize, tcsetattr, tcsetwinsize},
};
use signal_hook::{SigId, consts::SIGWINCH, low_level};

pub use crate::pump::Keyboard;
use crate::pump::Pump;

/// How the wait for something has ended
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Wait {
    Ready,
    Late,
    /// The user has pressed Ctrl+C.
    Cancel,
    /// The session ends.
    Stop,
}

/// Waits until there is something to read, and notices what the user does in the meantime.
pub trait Waiter {
    fn wait(&mut self, output: BorrowedFd, deadline: Instant) -> Wait;
}

pub trait User: Waiter {
    /// False if it is already clear that this is not possible. Otherwise, [`User::ask`] finds out.
    fn can_be_asked(&self) -> bool;
    fn ask(&mut self, dialog: &Dialog) -> Reply;
}

/// Somebody who can let a program of the host use the terminal
pub trait Screen {
    /// Like [`hotdesk_dialog::lend`], with the settings of the terminal from before ssh. A dialog that does not fit is not
    /// possible.
    fn lend(&mut self, dialog: Option<&Dialog>, agreed: char, run: &mut dyn FnMut()) -> Reply;
}

/// What a key leads to
#[derive(Debug, PartialEq, Eq)]
pub enum Reaction {
    /// The key goes on as if nobody had seen it.
    PassOn,
    /// This text is pasted instead.
    Paste(String),
    /// The user does not want it any more.
    Cancel,
    /// The session ends.
    Stop,
}

/// What the user types in the meantime is kept, and comes afterwards.
pub type React = dyn FnMut(&mut Keyboard) -> Reaction + Send;

/// A key that hotdesk reacts to: its letter, together with Ctrl
pub struct Shortcut {
    pub key: char,
    pub react: Box<React>,
}

/// Something else than the user that wants the terminal
pub struct Requests {
    /// Gets one byte for each request.
    pub arrived: PipeReader,
    /// The letter of the key with Ctrl that may be the reason for a request. The program gets it as usual.
    pub key: Option<char>,
    /// True while hotdesk uses the terminal, for whatever reason
    pub in_use: Arc<AtomicBool>,
    pub react: Box<Answer>,
}

/// Answers a request. The time is that of the key, if this is the first request after it and nothing else was typed since.
pub type Answer = dyn FnMut(&mut Keyboard, Option<Instant>) -> Reply + Send;

/// What to do besides passing everything on
#[derive(Default)]
pub struct Setup {
    pub shortcut: Option<Shortcut>,
    pub requests: Option<Requests>,
    /// Without it, hotdesk does not stop together with the program.
    pub stops: Option<Stops>,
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
        let original = tcgetattr(stdin())?;
        tcsetattr(&theirs, OptionalActions::Now, &original)?;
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
                original,
            };
            // It only fails if one of the terminals is gone, which ends the session anyway.
            let _ = pump.run(setup);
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

    /// Changes where ssh reads from, and how it writes: also to the user's terminal, but that never blocks it, so that a
    /// dialog can stop it at any time.
    pub fn attach(&mut self, ssh: &mut Command) -> Result<()> {
        ssh.stdin(self.theirs.try_clone()?);
        if let Some(output) = self.output.take() {
            ssh.stdout(output);
        }
        Ok(())
    }

    /// From now on, what the user types goes to ssh, which has this process ID.
    pub fn start(&self, ssh: u32) {
        let ssh = i32::try_from(ssh).ok().and_then(Pid::from_raw);
        if let (Some(sender), Some(ssh)) = (&self.ssh, ssh) {
            // The thread waits for it.
            let _ = sender.send(ssh);
        }
    }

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

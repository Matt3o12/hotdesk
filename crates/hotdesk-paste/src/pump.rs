//! Passes on what the user types, unchanged and in order.

use std::{
    collections::VecDeque,
    io::{PipeReader, stdin},
    os::fd::{AsFd, BorrowedFd, OwnedFd},
    process::ChildStdout,
    time::{Duration, Instant},
};

use anyhow::Result;
use hotdesk_dialog::{Dialog, Program, Reply};
use rustix::{
    event::{PollFd, PollFlags, Timespec, poll},
    io::{Errno, read, write},
    process::{Pid, Signal, kill_process},
    termios::{LocalModes, OptionalActions, tcgetattr, tcgetwinsize, tcsetattr, tcsetwinsize},
};

use crate::{
    delivery::{Delivery, Reaction, User, Waiter},
    keys::{Key, Keys, Part},
};

/// How often to look whether ssh is connected
const CONNECT_INTERVAL: Duration = Duration::from_millis(2);

/// A terminal sends a sequence at once, so its rest comes much earlier.
const SEQUENCE_TIMEOUT: Duration = Duration::from_millis(50);

/// How the wait for a program has ended that is part of a paste
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Wait {
    Ready,
    Late,
    /// The user has pressed Ctrl+C.
    Cancel,
    /// The session ends.
    Stop,
}

enum Event {
    /// The position of the file
    Ready(usize),
    Late,
    Stop,
}

/// What the user has typed, and nobody has got yet
struct Typed {
    keys: Keys,
    parts: VecDeque<Part>,
    buffer: Vec<u8>,
}

impl Typed {
    /// Reads what has come after this pause. Returns false if the terminal is gone.
    fn read(&mut self, pause: Duration) -> Result<bool> {
        let count = match read(stdin(), &mut self.buffer) {
            Err(Errno::INTR | Errno::AGAIN) => return Ok(true),
            count => count?,
        };
        let bytes = self.buffer.get(..count).unwrap_or_default();
        self.parts.extend(self.keys.feed(bytes, pause));
        Ok(count > 0)
    }

    /// Everything since the last key that was found, to look at it again. Whoever gets it then sees all of something that
    /// has begun to arrive.
    fn take(&mut self) -> Vec<u8> {
        let parts = self.parts.drain(..).flat_map(|part| match part {
            Part::Keys(bytes) | Part::Key { bytes, .. } => bytes,
        });
        let mut bytes: Vec<u8> = parts.collect();
        bytes.extend(self.keys.release());
        self.keys = Keys::new();
        bytes
    }

    fn has_ctrl_c(&self) -> bool {
        let is_ctrl_c = |part: &Part| matches!(part, Part::Key { key, .. } if *key == Key::CtrlC);
        self.parts.iter().any(is_ctrl_c)
    }
}

/// The user during a paste
struct Keyboard<'a> {
    pump: &'a Pump,
    typed: &'a mut Typed,
}

impl Waiter for Keyboard<'_> {
    fn wait(&mut self, output: &ChildStdout, deadline: Instant) -> Wait {
        let wait = self.pump.wait_for_copy(output, deadline, self.typed);
        wait.unwrap_or(Wait::Stop)
    }
}

impl User for Keyboard<'_> {
    fn can_be_asked(&self) -> bool {
        self.pump.can_ask && !hotdesk_dialog::cannot_work()
    }

    fn ask(&mut self, dialog: &Dialog) -> Reply {
        let Pump {
            ours,
            theirs,
            stopped,
            resized,
            ssh,
            can_ask: _,
        } = self.pump;
        let program = Program {
            id: *ssh,
            theirs,
            ours,
            resized,
            stopped,
        };
        let mut rest = self.typed.take();
        let reply = hotdesk_dialog::ask(&program, dialog, &mut rest);
        let parts = self.typed.keys.feed(&rest, Duration::ZERO);
        self.typed.parts.extend(parts);
        reply
    }
}

pub struct Pump {
    pub ours: OwnedFd,
    pub theirs: OwnedFd,
    /// Closed on the other side at the end of the session
    pub stopped: PipeReader,
    /// Readable when the window has another size
    pub resized: PipeReader,
    pub ssh: Pid,
    /// Whether ssh can be stopped, because its output is a terminal of its own that never blocks
    pub can_ask: bool,
}

impl Pump {
    pub fn run(&self, mut delivery: Delivery) -> Result<()> {
        // It could have changed before anybody listened to the signal.
        self.resize()?;
        if !self.wait_for_ssh()? {
            return Ok(());
        }
        let mut typed = Typed {
            keys: Keys::new(),
            parts: VecDeque::new(),
            buffer: vec![0; 64 << 10],
        };
        loop {
            while let Some(part) = typed.parts.pop_front() {
                let is_done = match part {
                    Part::Key {
                        key: Key::CtrlV,
                        bytes,
                        is_whole,
                    } => self.paste(&mut delivery, &mut typed, &bytes, is_whole)?,
                    Part::Keys(bytes) | Part::Key { bytes, .. } => self.pass_on(&bytes)?,
                };
                if !is_done {
                    return Ok(());
                }
            }
            let start = Instant::now();
            let deadline = typed.keys.is_waiting().then(|| start + SEQUENCE_TIMEOUT);
            match self.wait(&[(stdin().as_fd(), PollFlags::IN)], deadline)? {
                Event::Stop => return Ok(()),
                Event::Late => {
                    let keys = typed.keys.release();
                    typed.parts.push_back(Part::Keys(keys));
                }
                Event::Ready(_) => {
                    if !typed.read(start.elapsed())? {
                        return Ok(());
                    }
                }
            }
        }
    }

    /// What is typed in the meantime is kept, and comes afterwards. Returns false at the end of the session.
    fn paste(
        &self,
        delivery: &mut Delivery,
        typed: &mut Typed,
        key: &[u8],
        is_whole: bool,
    ) -> Result<bool> {
        let reaction = delivery.react(&mut Keyboard { pump: self, typed });
        let text = match reaction {
            Reaction::PassOn => return self.pass_on(key),
            Reaction::Stop => return Ok(false),
            // A shell would only quote Ctrl+C after this key.
            Reaction::Cancel => None,
            Reaction::Paste(text) => Some(text),
        };
        // Half a sequence would confuse the program.
        if !is_whole && !self.pass_on(key)? {
            return Ok(false);
        }
        let Some(text) = text else { return Ok(true) };
        // Marked as pasted, so that no program takes the letters for commands
        self.pass_on(format!("\x1b[200~{text}\x1b[201~").as_bytes())
    }

    fn wait_for_copy(
        &self,
        output: &ChildStdout,
        deadline: Instant,
        typed: &mut Typed,
    ) -> Result<Wait> {
        loop {
            if typed.has_ctrl_c() {
                return Ok(Wait::Cancel);
            }
            let stdin = stdin();
            // The keyboard comes first. There may always be something to read from the program.
            let files = [stdin.as_fd(), output.as_fd()].map(|file| (file, PollFlags::IN));
            let start = Instant::now();
            match self.wait(&files, Some(deadline))? {
                Event::Ready(0) if typed.read(start.elapsed())? => {}
                Event::Ready(0) | Event::Stop => return Ok(Wait::Stop),
                Event::Ready(_) => return Ok(Wait::Ready),
                Event::Late => return Ok(Wait::Late),
            }
        }
    }

    /// Until then, Ctrl-C is a signal for hotdesk, and the terminal keeps what is typed. ssh changes its terminal when it
    /// is connected, and the user's gets the same settings. Returns false at the end of the session.
    fn wait_for_ssh(&self) -> Result<bool> {
        loop {
            let settings = tcgetattr(&self.theirs)?;
            if !settings.local_modes.contains(LocalModes::ICANON) {
                tcsetattr(stdin(), OptionalActions::Drain, &settings)?;
                return Ok(true);
            }
            let next = Instant::now() + CONNECT_INTERVAL;
            if matches!(self.wait(&[], Some(next))?, Event::Stop) {
                return Ok(false);
            }
        }
    }

    /// Returns false at the end of the session.
    fn pass_on(&self, mut bytes: &[u8]) -> Result<bool> {
        while !bytes.is_empty() {
            match write(&self.ours, bytes) {
                Ok(count) => bytes = bytes.get(count..).unwrap_or_default(),
                Err(Errno::INTR) => {}
                Err(Errno::AGAIN) => {
                    let ssh = (self.ours.as_fd(), PollFlags::OUT);
                    if matches!(self.wait(&[ssh], None)?, Event::Stop) {
                        return Ok(false);
                    }
                }
                Err(error) => return Err(error.into()),
            }
        }
        Ok(true)
    }

    /// Also takes care of the size of the window.
    fn wait(&self, files: &[(BorrowedFd, PollFlags)], deadline: Option<Instant>) -> Result<Event> {
        loop {
            let mut fds = vec![
                PollFd::new(&self.stopped, PollFlags::IN),
                PollFd::new(&self.resized, PollFlags::IN),
            ];
            fds.extend(files.iter().map(|(file, what)| PollFd::new(file, *what)));
            let left = deadline
                .map(|deadline| {
                    Timespec::try_from(deadline.saturating_duration_since(Instant::now()))
                })
                .transpose()?;
            let count = match poll(&mut fds, left.as_ref()) {
                Err(Errno::INTR) => continue,
                count => count?,
            };
            let mut ready = fds.iter().map(|fd| !fd.revents().is_empty());
            if ready.next() == Some(true) {
                return Ok(Event::Stop);
            }
            if ready.next() == Some(true) {
                read(&self.resized, &mut [0; 64])?;
                self.resize()?;
            }
            if let Some(position) = ready.position(|is_ready| is_ready) {
                return Ok(Event::Ready(position));
            }
            if count == 0 {
                return Ok(Event::Late);
            }
        }
    }

    /// ssh gets the signal from the user's terminal too, but maybe before its own one has the new size.
    fn resize(&self) -> Result<()> {
        tcsetwinsize(&self.theirs, tcgetwinsize(stdin())?)?;
        let _ = kill_process(self.ssh, Signal::WINCH);
        Ok(())
    }
}

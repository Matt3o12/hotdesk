//! Passes on what the user types, unchanged and in order.

use std::{
    collections::VecDeque,
    io::{PipeReader, stdin},
    os::fd::{AsFd, BorrowedFd, OwnedFd},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering::Relaxed},
    },
    time::{Duration, Instant},
};

use anyhow::Result;
use hotdesk_dialog::{Dialog, Program, Reply, Work};
use hotdesk_suspend::Suspended;
use rustix::{
    event::{PollFd, PollFlags, Timespec, poll},
    io::{Errno, read, write},
    process::{Pid, Signal, kill_process},
    termios::{
        LocalModes, OptionalActions, Termios, tcgetattr, tcgetwinsize, tcsetattr, tcsetwinsize,
    },
};

use crate::{
    Reaction, Requests, Screen, Setup, Shortcut, User, Wait, Waiter,
    keys::{CTRL_C, Keys, Part},
};

/// How often to look whether ssh is connected
const CONNECT_INTERVAL: Duration = Duration::from_millis(2);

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
    /// See [`Requests::key`].
    reason: Option<char>,
}

impl Typed {
    fn new(wanted: Vec<char>, reason: Option<char>) -> Self {
        Self {
            keys: Keys::new(wanted),
            parts: VecDeque::new(),
            buffer: vec![0; 64 << 10],
            reason,
        }
    }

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
            Part::Other { bytes, .. } | Part::Key { bytes, .. } => bytes,
        });
        let mut bytes: Vec<u8> = parts.collect();
        if let Part::Other { bytes: held, .. } = self.keys.release() {
            bytes.extend(held);
        }
        self.keys.restart();
        bytes
    }

    /// What was left over by whoever has used the terminal. It can be old, so none of it is the reason for a request.
    fn put_back(&mut self, bytes: &[u8]) {
        let parts = self.keys.feed(bytes, Duration::ZERO).into_iter();
        let reason = self.reason;
        self.parts.extend(parts.map(|part| match part {
            Part::Key { key, bytes, .. } if Some(key) == reason => Part::Other {
                bytes,
                is_typed: true,
            },
            part => part,
        }));
    }

    fn has_ctrl_c(&self) -> bool {
        let is_ctrl_c = |part: &Part| matches!(part, Part::Key { key, .. } if *key == CTRL_C);
        self.parts.iter().any(is_ctrl_c)
    }
}

/// The user while hotdesk reacts to something
pub struct Keyboard<'a> {
    pump: &'a Pump,
    typed: &'a mut Typed,
}

impl Waiter for Keyboard<'_> {
    fn wait(&mut self, output: BorrowedFd, deadline: Instant) -> Wait {
        let wait = self.pump.wait_for_program(output, deadline, self.typed);
        wait.unwrap_or(Wait::Stop)
    }
}

impl User for Keyboard<'_> {
    fn can_be_asked(&self) -> bool {
        self.pump.can_ask && !hotdesk_dialog::cannot_work()
    }

    fn ask(&mut self, dialog: &Dialog) -> Reply {
        self.use_screen(|program, rest| hotdesk_dialog::ask(program, dialog, rest))
    }
}

impl Screen for Keyboard<'_> {
    fn lend(&mut self, dialog: Option<&Dialog>, agreed: char, run: &mut dyn FnMut()) -> Reply {
        // Otherwise, the user could only decline again and again.
        let fits = dialog.is_none_or(hotdesk_dialog::fits);
        if !self.can_be_asked() || !fits {
            return Reply::Impossible;
        }
        let original = &self.pump.original;
        let mut run = || {
            let current = tcgetattr(stdin());
            let _ = tcsetattr(stdin(), OptionalActions::Drain, original);
            run();
            if let Ok(current) = current {
                let _ = tcsetattr(stdin(), OptionalActions::Drain, &current);
            }
        };
        self.use_screen(|program, rest| {
            let run = &mut run;
            hotdesk_dialog::lend(program, dialog, Work { agreed, run }, rest)
        })
    }
}

impl Keyboard<'_> {
    fn use_screen(&mut self, using: impl FnOnce(&Program, &mut Vec<u8>) -> Reply) -> Reply {
        let pump = self.pump;
        let program = Program {
            id: pump.ssh,
            theirs: &pump.theirs,
            ours: &pump.ours,
            resized: &pump.resized,
            stopped: &pump.stopped,
        };
        let mut rest = self.typed.take();
        let reply = using(&program, &mut rest);
        self.typed.put_back(&rest);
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
    /// The settings of the user's terminal before ssh has changed them
    pub original: Termios,
}

impl Pump {
    pub fn run(&self, setup: Setup) -> Result<()> {
        let Setup {
            mut shortcut,
            mut requests,
            stops,
        } = setup;
        // It could have changed before anybody listened to the signal.
        self.resize()?;
        if !self.wait_for_ssh()? {
            return Ok(());
        }
        let reason = requests.as_ref().and_then(|requests| requests.key);
        let wanted = [
            Some(CTRL_C),
            shortcut.as_ref().map(|shortcut| shortcut.key),
            reason,
        ];
        let wanted = wanted.into_iter().flatten().collect();
        let mut typed = Typed::new(wanted, reason);
        // When the user has pressed that key, if nothing was typed after it and nobody has used it yet
        let mut pressed: Option<Instant> = None;
        loop {
            while let Some(part) = typed.parts.pop_front() {
                match &part {
                    Part::Key { key, .. } => {
                        pressed = (Some(*key) == reason).then(Instant::now);
                    }
                    Part::Other { is_typed: true, .. } => pressed = None,
                    Part::Other { .. } => {}
                }
                let goes_on = match (part, &mut shortcut) {
                    (
                        Part::Key {
                            key,
                            bytes,
                            is_whole,
                        },
                        Some(shortcut),
                    ) if key == shortcut.key => {
                        let _used = requests.as_ref().map(InUse::new);
                        self.react(shortcut, &mut typed, &bytes, is_whole)?
                    }
                    (Part::Other { bytes, .. } | Part::Key { bytes, .. }, _) => {
                        self.pass_on(&bytes)?
                    }
                };
                if !goes_on {
                    return Ok(());
                }
            }
            let start = Instant::now();
            let deadline = typed.keys.patience().map(|patience| start + patience);
            let stdin = stdin();
            // The keyboard comes first, so that a key that was pressed before a request counts.
            let mut files = vec![(stdin.as_fd(), PollFlags::IN)];
            // In the middle of something, a request has to wait. Its rest would look like keys.
            let arrived = requests.as_ref().map(|it| it.arrived.as_fd());
            let waiting = [arrived, stops.as_ref().map(AsFd::as_fd)];
            let waiting = waiting.into_iter().flatten();
            let waiting = waiting.filter(|_| !typed.keys.is_inside());
            files.extend(waiting.map(|file| (file, PollFlags::IN)));
            match self.wait(&files, deadline)? {
                Event::Stop => return Ok(()),
                Event::Late => typed.parts.extend(typed.keys.give_up()),
                Event::Ready(0) => {
                    if !typed.read(start.elapsed())? {
                        return Ok(());
                    }
                }
                Event::Ready(1) if let Some(now) = &mut requests => {
                    read(&now.arrived, &mut [0])?;
                    let _used = InUse::new(now);
                    let keyboard = &mut Keyboard {
                        pump: self,
                        typed: &mut typed,
                    };
                    let is_stop = (now.react)(keyboard, pressed.take()) == Reply::Stopped;
                    if is_stop {
                        return Ok(());
                    }
                    // Signals about that went to the program that has used the terminal.
                    self.resize()?;
                }
                Event::Ready(_) => {
                    let Some(stops) = &stops else { continue };
                    // As ssh is stopped meanwhile, it gets the new size before the program goes on.
                    let resize = || drop(self.resize());
                    if stops.suspend(self.ssh, resize) == Suspended::Over {
                        return Ok(());
                    }
                }
            }
        }
    }

    /// What is typed in the meantime is kept, and comes afterwards. Returns false at the end of the session.
    fn react(
        &self,
        shortcut: &mut Shortcut,
        typed: &mut Typed,
        key: &[u8],
        is_whole: bool,
    ) -> Result<bool> {
        let reaction = (shortcut.react)(&mut Keyboard { pump: self, typed });
        let text = match reaction {
            Reaction::PassOn => return self.pass_on(key),
            Reaction::Stop => return Ok(false),
            // A shell would only quote Ctrl+C after Ctrl+V.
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

    fn wait_for_program(
        &self,
        output: BorrowedFd,
        deadline: Instant,
        typed: &mut Typed,
    ) -> Result<Wait> {
        loop {
            if typed.has_ctrl_c() {
                return Ok(Wait::Cancel);
            }
            let stdin = stdin();
            // The keyboard comes first. There may always be something to read from the program.
            let files = [stdin.as_fd(), output].map(|file| (file, PollFlags::IN));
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

/// Says that the terminal is in use until it is dropped.
struct InUse(Arc<AtomicBool>);

impl InUse {
    fn new(requests: &Requests) -> Self {
        requests.in_use.store(true, Relaxed);
        Self(Arc::clone(&requests.in_use))
    }
}

impl Drop for InUse {
    fn drop(&mut self) {
        self.0.store(false, Relaxed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Wherever the input is cut, a dialog gets all of it, and afterwards nothing is lost or in another order.
    #[test]
    fn nothing_is_lost_around_a_dialog() {
        let bytes = b"a\x16b\x07\x1b[103;5u\x1b]11;x\x07\x1b[200~c\x07\x1b[201~\x1b[11";
        for place in 0..=bytes.len() {
            let (before, during) = bytes.split_at(place);
            let mut typed = Typed::new(vec![CTRL_C, 'v', 'g'], Some('g'));
            typed.parts.extend(typed.keys.feed(before, Duration::ZERO));
            let mut rest = typed.take();
            assert_eq!(rest, before);
            assert!(typed.parts.is_empty());

            rest.extend(during);
            typed.put_back(&rest);
            // An old key is not the reason for a request, but the others still count.
            let keys = typed.parts.iter().filter_map(|part| match part {
                Part::Key { key, .. } => Some(*key),
                Part::Other { .. } => None,
            });
            assert_eq!(keys.collect::<Vec<_>>(), ['v']);
            assert_eq!(typed.take(), bytes);
        }
    }
}

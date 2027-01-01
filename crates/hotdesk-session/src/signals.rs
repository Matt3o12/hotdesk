use std::{
    io::Read,
    os::{fd::AsFd, unix::net::UnixStream},
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{AtomicUsize, Ordering},
    },
    time::Instant,
};

use anyhow::{Result, ensure};
use hotdesk_run::VmProcess;
use rustix::{
    event::{PollFd, PollFlags, Timespec, poll},
    io::Errno,
};
use signal_hook::{
    consts::{SIGCHLD, SIGHUP, SIGINT, SIGQUIT, SIGTERM},
    flag,
    low_level::pipe,
};

use crate::ending::{Ending, Step};

/// Collects signals, so that nothing ends hotdesk before it has cleaned up.
///
/// Signals that were ignored when hotdesk started stay ignored, for example with `nohup`.
#[derive(Debug)]
pub struct Signals {
    /// Readable after a signal.
    wake: UnixStream,
    /// The last signal that asked hotdesk to end, or 0.
    stop: Arc<AtomicUsize>,
    ending: Arc<Ending>,
    /// What the thread for the end of a session needs, until it starts
    for_ending: Mutex<Option<(UnixStream, UnixStream)>>,
}

impl Signals {
    pub fn register() -> Result<Self> {
        let (wake, sender) = UnixStream::pair()?;
        wake.set_nonblocking(true)?;
        let stop = Arc::new(AtomicUsize::new(0));
        let (requests, request) = UnixStream::pair()?;
        for signal in [SIGHUP, SIGINT, SIGQUIT, SIGTERM] {
            if is_ignored(signal) {
                continue;
            }
            flag::register_usize(signal, Arc::clone(&stop), signal.try_into()?)?;
            // Closing a window can send several of this one, and nobody waits then.
            if signal != SIGHUP {
                pipe::register(signal, request.try_clone()?)?;
            }
            pipe::register(signal, sender.try_clone()?)?;
        }
        // The end of a child process
        pipe::register(SIGCHLD, sender.try_clone()?)?;
        Ok(Self {
            wake,
            stop,
            ending: Arc::new(Ending::new()),
            for_ending: Mutex::new(Some((requests, sender))),
        })
    }

    /// The signal that asked hotdesk to end, if there was one.
    pub fn stop(&self) -> Option<i32> {
        match self.stop.load(Ordering::SeqCst) {
            0 => None,
            signal => i32::try_from(signal).ok(),
        }
    }

    /// The same for another thread: 0 as long as there was none.
    pub fn share(&self) -> Arc<AtomicUsize> {
        Arc::clone(&self.stop)
    }

    /// Tells what hotdesk does at the end of a session. From the first time on, a signal only shows a message, and
    /// another one forces the exit.
    pub fn begin_step(&self, step: Step) {
        self.ending.set_step(step);
        let mut for_ending = self
            .for_ending
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        // Only the first time
        if let Some((requests, wake)) = for_ending.take() {
            Arc::clone(&self.ending).watch(requests, wake, Arc::clone(&self.stop));
        }
    }

    /// The VM that must not go on after a forced exit.
    pub fn set_vm(&self, vm: VmProcess) {
        self.ending.set_vm(vm);
    }

    /// Whether the user has forced the exit. Then there is only a moment left.
    pub fn is_over(&self) -> bool {
        self.ending.is_over()
    }

    /// Fails if the user has forced the exit.
    pub fn check_over(&self) -> Result<()> {
        ensure!(!self.is_over(), "a further signal has ended the wait");
        Ok(())
    }

    /// Waits until there is a signal, something to read, or the deadline has passed. Returns
    /// whether there is something to read.
    pub fn wait(&self, input: Option<&impl AsFd>, deadline: Option<Instant>) -> Result<bool> {
        let mut fds = vec![PollFd::new(&self.wake, PollFlags::IN)];
        fds.extend(input.map(|input| PollFd::new(input, PollFlags::IN)));

        let timeout = deadline
            .map(|deadline| Timespec::try_from(deadline.saturating_duration_since(Instant::now())))
            .transpose()?;
        match poll(&mut fds, timeout.as_ref()) {
            Ok(_) | Err(Errno::INTR) => {}
            Err(error) => return Err(error.into()),
        }
        let readable = fds.get(1).is_some_and(|fd| !fd.revents().is_empty());

        // The caller looks at everything after each signal, so their number does not matter.
        let _ = (&self.wake).read(&mut [0; 64]);
        Ok(readable)
    }
}

#[allow(
    unsafe_code,
    reason = "no safe interface tells how a signal is handled"
)]
fn is_ignored(signal: i32) -> bool {
    let mut action = std::mem::MaybeUninit::<libc::sigaction>::uninit();
    // SAFETY: Without a new action, this only writes the current one to a place of the right type.
    // It is only read if the call has succeeded.
    unsafe {
        libc::sigaction(signal, std::ptr::null(), action.as_mut_ptr()) == 0
            && action.assume_init().sa_sigaction == libc::SIG_IGN
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        io::Write,
        thread::{sleep, spawn},
        time::Duration,
    };

    impl Signals {
        /// Without real signals, which would reach all tests.
        pub fn for_tests() -> Self {
            let (wake, mut sender) = UnixStream::pair().unwrap();
            wake.set_nonblocking(true).unwrap();
            // Otherwise, the end of a child process would wake up whoever waits. Ends with the other side.
            spawn(move || {
                while sender.write_all(&[0]).is_ok() {
                    sleep(Duration::from_millis(5));
                }
            });
            Self {
                wake,
                stop: Arc::default(),
                ending: Arc::new(Ending::new()),
                for_ending: Mutex::default(),
            }
        }

        /// As if this signal had asked hotdesk to end
        pub fn receive(&self, signal: usize) {
            self.stop.store(signal, Ordering::SeqCst);
        }

        pub fn force_exit(&self) {
            self.ending.force();
        }

        pub fn step(&self) -> Step {
            self.ending.step()
        }

        /// Whether a signal already means that the user does not want to wait for the end.
        pub fn is_ending(&self) -> bool {
            self.ending.has_begun()
        }
    }
}

use std::{
    io::Read,
    os::{fd::AsFd, unix::net::UnixStream},
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    time::Instant,
};

use anyhow::Result;
use rustix::{
    event::{PollFd, PollFlags, Timespec, poll},
    io::Errno,
};
use signal_hook::{
    consts::{SIGCHLD, SIGHUP, SIGINT, SIGQUIT, SIGTERM},
    flag,
    low_level::pipe,
};

/// Collects signals, so that nothing ends hotdesk before it has cleaned up.
///
/// Signals that were ignored when hotdesk started stay ignored, for example with `nohup`.
#[derive(Debug)]
pub struct Signals {
    /// Readable after a signal.
    wake: UnixStream,
    /// The last signal that asked hotdesk to end, or 0.
    stop: Arc<AtomicUsize>,
    /// Somebody has asked since this was last read.
    impatient: Arc<AtomicBool>,
}

impl Signals {
    pub fn register() -> Result<Self> {
        let (wake, sender) = UnixStream::pair()?;
        wake.set_nonblocking(true)?;
        let stop = Arc::new(AtomicUsize::new(0));
        let impatient = Arc::new(AtomicBool::new(false));
        for signal in [SIGHUP, SIGINT, SIGQUIT, SIGTERM] {
            if is_ignored(signal) {
                continue;
            }
            flag::register_usize(signal, Arc::clone(&stop), signal.try_into()?)?;
            // Closing a window can send several of this one, and nobody waits then.
            if signal != SIGHUP {
                flag::register(signal, Arc::clone(&impatient))?;
            }
            pipe::register(signal, sender.try_clone()?)?;
        }
        // The end of a child process
        pipe::register(SIGCHLD, sender)?;
        Ok(Self {
            wake,
            stop,
            impatient,
        })
    }

    /// The signal that asked hotdesk to end, if there was one.
    pub fn stop(&self) -> Option<i32> {
        match self.stop.load(Ordering::SeqCst) {
            0 => None,
            signal => i32::try_from(signal).ok(),
        }
    }

    /// Whether somebody has asked hotdesk to end since the last call.
    pub fn is_impatient(&self) -> bool {
        self.impatient.swap(false, Ordering::SeqCst)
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

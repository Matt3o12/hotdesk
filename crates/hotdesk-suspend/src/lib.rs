//! Stops hotdesk together with the program in the VM, so that the user is back in their shell, as with a local program.
//!
//! The VM connects to a socket when the program has stopped itself. The end of that connection continues the program. So the
//! worst that a VM can do here is what the program could do anyway.
//!
//! hotdesk stops its whole process group, because the user's shell may have started a script around it, and waits for that.
//! ssh is in this group. The VM and what belongs to it are not, so its programs go on.

use std::{
    fs,
    io::stdin,
    os::{
        fd::{AsFd, BorrowedFd},
        unix::net::UnixListener,
    },
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    thread::sleep,
    time::Duration,
};

use anyhow::{Context, Result};
use hotdesk_dialog::Paused;
use hotdesk_terminal::Terminal;
use rustix::{
    process::{Pid, Signal, WaitOptions, getpgrp, kill_current_process_group, waitpid},
    termios::{OptionalActions, tcgetattr, tcgetpgrp, tcsetattr},
};

/// More than it takes until this process has stopped after the signal. Another thread can receive it, so this one may go
/// on for a moment.
const STOP_TIME: Duration = Duration::from_millis(100);

/// What is left to do afterwards
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Suspended {
    /// The program goes on.
    Continued,
    /// A signal has asked hotdesk to end in the meantime. The terminal is in order, and may belong to somebody else.
    Over,
}

/// Where the VM says that the program has stopped itself
pub struct Stops {
    listener: UnixListener,
    socket: PathBuf,
    /// As it was before the program
    terminal: Terminal,
    /// Not 0 once a signal has asked hotdesk to end
    signal: Arc<AtomicUsize>,
    was_over: Arc<AtomicBool>,
}

impl AsFd for Stops {
    /// Can be read when it is time for [`Stops::suspend`].
    fn as_fd(&self) -> BorrowedFd<'_> {
        self.listener.as_fd()
    }
}

impl Drop for Stops {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.socket);
    }
}

impl Stops {
    /// Creates the socket. The terminal still has to be as the user's shell needs it.
    pub fn listen(socket: PathBuf, signal: Arc<AtomicUsize>) -> Result<Self> {
        let listen = || {
            let listener = UnixListener::bind(&socket)?;
            listener.set_nonblocking(true)?;
            Ok::<_, std::io::Error>(listener)
        };
        Ok(Self {
            listener: listen().context("cannot listen for a suspended program")?,
            socket,
            terminal: Terminal::save(),
            signal,
            was_over: Arc::default(),
        })
    }

    pub fn socket(&self) -> &Path {
        &self.socket
    }

    /// True once [`Stops::suspend`] has returned [`Suspended::Over`]. Nobody should touch the terminal then.
    pub fn was_over(&self) -> Arc<AtomicBool> {
        Arc::clone(&self.was_over)
    }

    /// Returns when the user has continued hotdesk. If nobody could do that, the program goes on at once. `program` is the
    /// ssh that writes to the terminal, and `resize` tells it how large the window is now.
    pub fn suspend(&self, program: Pid, resize: impl FnOnce()) -> Suspended {
        // Its end continues the program in the VM, after everything else here.
        let Ok(_asking) = self.listener.accept() else {
            return Suspended::Continued;
        };
        if !can_be_continued() {
            return Suspended::Continued;
        }
        // Otherwise, it could still write something after the reset. This only fails if it has just ended.
        let Ok(paused) = Paused::new(program) else {
            return Suspended::Continued;
        };
        let settings = tcgetattr(stdin());
        self.terminal.reset();
        loop {
            let _ = kill_current_process_group(Signal::TSTP);
            sleep(STOP_TIME);
            // After `bg`, the terminal still belongs to the shell. Local programs that need it stop again, too.
            let stops_again = !is_in_foreground() && can_be_continued();
            if self.signal.load(Ordering::SeqCst) != 0 {
                self.was_over.store(true, Ordering::SeqCst);
                return Suspended::Over;
            }
            if !stops_again {
                break;
            }
        }
        if let Ok(settings) = settings {
            let _ = tcsetattr(stdin(), OptionalActions::Now, &settings);
        }
        resize();
        drop(paused);
        Suspended::Continued
    }
}

fn is_in_foreground() -> bool {
    tcgetpgrp(stdin()).is_ok_and(|group| group == getpgrp())
}

/// Whether there is a shell that would notice that this process group has stopped. Otherwise, the system ignores the signal,
/// and the only way to find that out is to try it, with a process that nobody misses.
fn can_be_continued() -> bool {
    let probe = Command::new("/bin/sh")
        .args(["-c", "kill -TSTP $$"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
    let Ok(mut probe) = probe else { return false };
    let status = waitpid(Some(Pid::from_child(&probe)), WaitOptions::UNTRACED);
    let has_stopped = matches!(status, Ok(Some((_, status))) if status.stopped());
    if has_stopped {
        let _ = probe.kill();
        let _ = probe.wait();
    }
    has_stopped
}

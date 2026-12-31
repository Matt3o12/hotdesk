//! Stops the program that uses the terminal for as long as the dialog is on the screen.

use std::{
    os::unix::process::CommandExt,
    process::{Child, Command, Stdio},
    thread::sleep,
    time::Duration,
};

use anyhow::{Result, bail};
use rustix::process::{Pid, Signal, WaitId, WaitIdOptions, kill_process, waitid};

/// Continues the process when it is dropped, also after an error or a panic.
pub struct Paused {
    process: Pid,
    /// Continues it if this process is killed. Its input is a pipe that ends then.
    guard: Child,
}

impl Paused {
    /// Returns once the process is really stopped. What it writes must not be able to block it: macOS already says that
    /// a process is stopped while a write goes on.
    ///
    /// It has to be a child that nobody has waited for. This does not take its exit status away from anybody, because
    /// it only asks whether it is stopped.
    pub fn new(process: Pid) -> Result<Self> {
        let guard = Command::new("/bin/sh")
            .args(["-c", "read -r _; kill -CONT \"$1\"", "sh"])
            .arg(process.as_raw_nonzero().to_string())
            // No signal of the terminal should reach it.
            .process_group(0)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()?;
        let paused = Self { process, guard };
        kill_process(process, Signal::STOP)?;
        for _ in 0..500 {
            let options = WaitIdOptions::STOPPED | WaitIdOptions::NOHANG;
            if waitid(WaitId::Pid(process), options)?.is_some_and(|status| status.stopped()) {
                return Ok(paused);
            }
            sleep(Duration::from_millis(1));
        }
        bail!("the program does not stop")
    }
}

impl Drop for Paused {
    fn drop(&mut self) {
        let _ = kill_process(self.process, Signal::CONT);
        let _ = self.guard.kill();
        let _ = self.guard.wait();
    }
}

#[cfg(test)]
mod integration {
    use super::*;

    fn is_continued(process: Pid) -> bool {
        let options = WaitIdOptions::CONTINUED | WaitIdOptions::NOHANG;
        let status = waitid(WaitId::Pid(process), options).unwrap();
        status.is_some_and(|status| status.continued())
    }

    fn wait_until_it_runs(process: Pid) {
        // Only a very busy computer needs more than a moment.
        for _ in 0..3000 {
            if is_continued(process) {
                return;
            }
            sleep(Duration::from_millis(10));
        }
        panic!("still stopped");
    }

    #[test]
    fn nothing_stays_stopped() {
        let mut process = Command::new("sleep").arg("100").spawn().unwrap();
        let id = Pid::from_child(&process);
        let paused = Paused::new(id).unwrap();
        assert!(!is_continued(id));
        drop(paused);
        wait_until_it_runs(id);

        // As if this process was killed: nobody drops it, and the pipe ends.
        let mut paused = std::mem::ManuallyDrop::new(Paused::new(id).unwrap());
        assert!(!is_continued(id));
        drop(paused.guard.stdin.take());
        wait_until_it_runs(id);
        paused.guard.wait().unwrap();
        process.kill().unwrap();
        process.wait().unwrap();
        assert!(Paused::new(id).is_err());
    }
}

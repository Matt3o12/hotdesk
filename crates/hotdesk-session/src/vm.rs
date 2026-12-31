//! The running VM, and what can happen while waiting for it.

use std::{
    ffi::OsStr,
    fs::{self, File},
    io::Read,
    os::{fd::OwnedFd, unix::process::CommandExt},
    path::{Path, PathBuf},
    process::{ExitStatus, Stdio},
    sync::Arc,
    thread::{JoinHandle, spawn},
    time::{Duration, Instant},
};

use anyhow::{Context, Error, Result, anyhow, bail, ensure};
use hotdesk_notice::notice;
use hotdesk_rules::{Finish, Plan};
use hotdesk_run::Run;
use hotdesk_setup::Saved;
use hotdesk_ssh::{Client, Connection, Program, SSH_ERROR, code, silent};
use tracing::warn;

use crate::{
    console::Console, door::Door, ports::Open, signals::Signals, start::START_TIMEOUT,
    storing::Storing,
};

/// How long to look for the reason when the connection is lost.
pub const LOST_TIMEOUT: Duration = Duration::from_secs(2);

/// How long to wait for the end of what a VM has written whose process is gone.
const LAST_OUTPUT_TIMEOUT: Duration = Duration::from_secs(1);

/// How long the process of a killed VM may take to end if its disks are needed. On a busy computer, one with much
/// memory can need a while, and giving up loses what is on them.
const KILL_TIMEOUT: Duration = Duration::from_secs(30);

/// How long the VM may take to answer a question at the end of a session. The user waits for this, and an
/// agent could have replaced what the VM looks at with something that never ends.
const ANSWER_TIMEOUT: Duration = Duration::from_secs(3);

/// How often to look whether the host has stored the disk.
const STORING_INTERVAL: Duration = Duration::from_millis(5);

/// More than the setup of a VM has to say if it succeeds. Usually, that is nothing.
const MAX_WARNINGS: usize = 10;

/// More than a VM has to say about its disk.
const MAX_RESULT: u64 = 16 << 20;

/// The same for the reason if it could not finish.
const MAX_ERRORS: u64 = 1 << 16;

/// More than the answer to a question at the end of a session needs.
const MAX_ANSWER: u64 = 1 << 10;

/// Why a session has ended before its program. It also tells whether the VM can still be used, for example to finish
/// writing to folders of the host.
#[derive(Debug)]
pub enum End {
    /// The user wants to stop. The VM still runs if it was ready.
    Stopped,
    /// The VM has stopped, was restarted, or cannot be reached.
    VmLost(Error),
    /// Something on the host has failed. Whether the VM still works is not known. The log gets this error, so it must
    /// never contain anything that the VM has written. Every `?` on an error of the host leads here.
    Failed(Error),
}

impl From<Error> for End {
    fn from(error: Error) -> Self {
        Self::Failed(error)
    }
}

/// The name of the file in the folder of the run that [`login`] is about
const LOGIN: &str = "connected";

/// Everything here returns early if the session cannot go on.
pub struct Vm<'a> {
    pub console: Console,
    pub run: Run,
    pub signals: &'a Signals,
    /// For programs of the user
    pub connection: Connection,
    /// The same for the VM's root
    pub root: Connection,
    /// Until then, the main program has to be logged in.
    pub deadline: Instant,
    /// For other programs of the user
    pub door: Arc<Door>,
    /// Closed when the VM is no longer used
    pub _ports: Option<Open>,
    /// What the VM's process needs to stay open
    pub _open: Vec<OwnedFd>,
}

impl Vm<'_> {
    /// Waits until something happens or the deadline has passed. Fails if the session cannot go
    /// on.
    ///
    /// A crash or a reboot may not stop the VM: with some backends, it starts again in the same
    /// process, and connections to it hang.
    fn wait(&mut self, deadline: Option<Instant>) -> Result<(), End> {
        self.read_console(deadline)?;
        if self.signals.stop().is_some() {
            return Err(End::Stopped);
        }
        if let Some(status) = self.run.vm_exit()? {
            // The process is gone, so this ends, unless the system cannot end one of its helpers.
            let end = Instant::now() + LAST_OUTPUT_TIMEOUT;
            while self.console.reader().is_some() && Instant::now() < end {
                self.read_console(Some(end))?;
            }
            if !self.console.is_crashed() {
                return Err(self.lost(&format!("the VM has stopped ({status})")));
            }
        }
        if self.console.is_crashed() {
            return Err(self.lost("the VM has crashed"));
        }
        if self.console.is_restarted() {
            return Err(self.lost("the VM was restarted, which ends the session"));
        }
        Ok(())
    }

    /// Waits for a signal, the console, or the deadline, whatever comes first. Whoever waits for the VM has to do it with
    /// this, because the VM hangs if nobody reads what it writes.
    fn read_console(&mut self, deadline: Option<Instant>) -> Result<()> {
        if self.signals.wait(self.console.reader(), deadline)? {
            self.console.read();
        }
        Ok(())
    }

    /// Waits for the end of the client. Returns nothing if the deadline has passed before that.
    fn wait_for_exit(
        &mut self,
        client: &mut Client,
        deadline: Option<Instant>,
    ) -> Result<Option<ExitStatus>, End> {
        loop {
            if let Some(status) = client.exit()? {
                return Ok(Some(status));
            }
            self.wait(deadline)?;
            if deadline.is_some_and(|deadline| Instant::now() >= deadline) {
                return Ok(None);
            }
        }
    }

    pub fn wait_until_ready(&mut self) -> Result<(), End> {
        while !self.console.is_ready() {
            self.wait(Some(self.deadline))?;
            if Instant::now() >= self.deadline {
                return Err(self.timeout("booting"));
            }
        }
        Ok(())
    }

    /// Writes files and mounts folders in the VM.
    pub fn set_up(&mut self, plan: &Plan) -> Result<(), End> {
        let setup = hotdesk_setup::setup(plan);
        // With files instead of pipes, nobody has to wait for the other side.
        let input = self.run.path().join("setup");
        let log = self.run.path().join("setup.log");
        fs::write(&input, setup.input).context("cannot store files for the VM")?;
        let opened = File::open(&input).context("cannot store files for the VM")?;
        // It can contain secrets, which should not stay behind if hotdesk is killed.
        fs::remove_file(&input).context("cannot store files for the VM")?;
        let mut client = Client::start(
            self.root
                .script(&setup.command)
                .stdin(opened)
                .stdout(Stdio::null())
                .stderr(File::create(&log).context("cannot store files for the VM")?),
        )?;
        let status = self.wait_for_exit(&mut client, Some(self.deadline))?;
        let status = status.ok_or_else(|| self.timeout("being set up"))?;
        let messages = fs::read(&log).unwrap_or_default();
        let messages = String::from_utf8_lossy(&messages);
        if !status.success() {
            return Err(self.lost_because("cannot set up the VM", messages.trim()));
        }
        for warning in messages.lines().take(MAX_WARNINGS) {
            notice(warning);
        }
        Ok(())
    }

    /// Runs a script as root and returns what it writes. It has to succeed.
    pub fn ask(&mut self, script: &str, storing: &mut Storing) -> Result<Vec<u8>, End> {
        let mut client = Client::start(
            self.root
                .script(script.as_ref())
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped()),
        )?;
        let answer = read(client.0.stdout.take(), MAX_RESULT + 1);
        let errors = read(client.0.stderr.take(), MAX_ERRORS);
        let status = loop {
            let deadline = storing.check();
            if let Some(status) = self.wait_for_exit(&mut client, Some(deadline))? {
                break status;
            }
            if storing.rest().is_zero() {
                return Err(self.lost(TOO_LONG));
            }
        };
        // Both end with ssh.
        let answer = answer.join().unwrap_or_default();
        let errors = errors.join().unwrap_or_default();
        if answer.len() as u64 > MAX_RESULT {
            let error = anyhow!("the VM has too much to say about its disk");
            return Err(End::VmLost(error));
        }
        if !status.success() {
            let errors = String::from_utf8_lossy(&errors);
            return Err(self.lost_because("the VM could not finish", errors.trim()));
        }
        Ok(answer)
    }

    /// Ends the VM, so that its disks can be used. Whatever it has not written yet is lost.
    pub fn stop(&mut self, storing: &mut Storing) -> Result<()> {
        self.run.stop_vm_within(KILL_TIMEOUT, &mut || {
            storing.check();
            self.signals.stop().is_some()
        })
    }

    /// Lets the VM finish writing to folders of the host. Fails if it has not confirmed that. Returns what has something
    /// to do after that.
    pub fn flush<'a>(&mut self, plan: &'a Plan, storing: &mut Storing) -> Result<Vec<&'a Finish>> {
        let script = hotdesk_setup::flush(plan);
        let result = self.finish(&script, storing.half(), storing)?;
        ensure!(result.status?, "the VM could not store your folders");
        Ok(hotdesk_setup::needed(plan, &result.output))
    }

    /// Fails if not everything is done.
    pub fn finish_part(&mut self, part: &Finish, storing: &mut Storing) -> Result<()> {
        let script = part.script.as_ref();
        let result = self.finish(script, storing.half(), storing)?;
        let is_done = result.status?;
        let output = String::from_utf8_lossy(&result.output);
        if let Some(reason) = output.lines().last() {
            bail!("{reason}");
        }
        ensure!(is_done, "the VM could not finish it");
        Ok(())
    }

    /// Runs a script that finds something out at the end, and returns what it prints if it succeeds.
    pub fn answer(&mut self, script: &OsStr, storing: &mut Storing) -> Option<Vec<u8>> {
        let result = self.finish(script, ANSWER_TIMEOUT.min(storing.half()), storing);
        if let Ok(Finished {
            status: Ok(true),
            output,
        }) = result
        {
            return Some(output);
        }
        None
    }

    /// Stops everything in the VM, and then the VM itself. `keep` receives each of the disks with caches that has
    /// changed, with its position. Returns those that are lost, because they are not complete, or because the user does
    /// not want to wait.
    pub fn save_caches(
        &mut self,
        plan: &Plan,
        disks: &[PathBuf],
        storing: &mut Storing,
        keep: &dyn Fn(usize, &Path) -> Result<()>,
    ) -> Result<Vec<(usize, Error)>> {
        // Services come before the disks.
        let script = hotdesk_setup::save_caches(plan, storing.half());
        let result = self.finish(&script, storing.rest(), storing)?;
        let output = String::from_utf8_lossy(&result.output);
        let mut ready = Vec::new();
        let mut lost = Vec::new();
        for (position, disk) in disks.iter().enumerate() {
            let reason = match Saved::find(&output, position) {
                Some(Saved::Unchanged) => continue,
                // Nothing in the VM uses it any more, so this still holds if something else has failed after that.
                Some(Saved::Ready) => {
                    ready.push((position, disk));
                    continue;
                }
                Some(Saved::Failed(reason)) => {
                    anyhow!("the VM could not finish them ({reason})")
                }
                None => match &result.status {
                    Err(error) => anyhow!("{error:#}"),
                    Ok(_) => anyhow!("the VM could not finish them"),
                },
            };
            lost.push((position, reason));
        }
        if ready.is_empty() {
            return Ok(lost);
        }
        // Otherwise, it could still write to them.
        let stopped = self.run.stop_vm_within(KILL_TIMEOUT, &mut || {
            storing.check();
            self.signals.is_over()
        });
        if let Err(error) = stopped {
            lost.extend(
                ready
                    .into_iter()
                    .map(|(position, _)| (position, anyhow!("{error:#}"))),
            );
            return Ok(lost);
        }
        for (position, disk) in ready {
            let stored = store_disk(disk, self.signals, || {
                storing.check();
                self.signals.check_over()
            });
            let kept = stored.and_then(|()| {
                check_clean(disk, "their disk")?;
                keep(position, disk)
            });
            lost.extend(kept.err().map(|error| (position, error)));
        }
        Ok(lost)
    }

    /// Fails with the reason if the VM cannot do anything any more.
    pub fn check_running(&mut self) -> Result<()> {
        ensure!(self.run.vm_exit()?.is_none(), "the VM has stopped");
        ensure!(!self.console.is_crashed(), "the VM has crashed");
        ensure!(!self.console.is_restarted(), "the VM was restarted");
        Ok(())
    }

    /// Runs a script as root after the program has ended. This also happens after a signal. Only a
    /// forced exit ends it early, and then this fails.
    fn finish(
        &mut self,
        script: &OsStr,
        timeout: Duration,
        storing: &mut Storing,
    ) -> Result<Finished> {
        let end = Instant::now() + timeout;
        let mut client = Client::start(
            self.root
                .script(script)
                // Ctrl-C in the terminal should not end it.
                .process_group(0)
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::null()),
        )?;
        let output = read(client.0.stdout.take(), MAX_ANSWER);
        let status = loop {
            self.signals.check_over()?;
            if let Some(status) = client.exit()? {
                break Ok(status.success());
            }
            if Instant::now() >= end {
                break Err(anyhow!(TOO_LONG));
            }
            let wake = storing.check().min(end);
            self.read_console(Some(wake))?;
            if let Err(reason) = self.check_running() {
                break Err(reason);
            }
        };
        // The output ends with ssh.
        drop(client);
        let output = output.join().unwrap_or_default();
        Ok(Finished { status, output })
    }

    /// Whether the main program has started, or was about to
    pub fn is_logged_in(&self) -> bool {
        login(&self.run).exists()
    }

    /// Returns the status of the main program. The VM still runs then.
    pub fn wait_for_program(&mut self, client: &mut Client, program: &Program) -> Result<u8, End> {
        let mut deadline = Some(self.deadline);
        let status = loop {
            if let Some(status) = self.wait_for_exit(client, deadline)? {
                break status;
            }
            // Whether the login has succeeded only matters when time is up.
            if !self.is_logged_in() {
                return Err(self.timeout("logging the user in"));
            }
            deadline = None;
        };

        let status = code(status).context("ssh was stopped by a signal")?;
        if status != SSH_ERROR {
            return Ok(status);
        }
        if !self.is_logged_in() {
            return Err(self.lost("cannot log in to the VM"));
        }
        if self.has_ended(program)? {
            return Ok(status);
        }
        Err(self.lost("the connection to the VM was lost, which ends the session"))
    }

    /// Whether the program has ended by itself with the status that ssh uses for its errors.
    /// Fails with the reason if the VM is about to stop.
    fn has_ended(&mut self, program: &Program) -> Result<bool, End> {
        let deadline = Instant::now() + LOST_TIMEOUT;
        let mut check = Client::start(silent(&mut self.connection.check_ended(program)))?;
        while Instant::now() < deadline {
            if check.exit()?.is_some_and(|status| status.success()) {
                return Ok(true);
            }
            self.wait(Some(deadline))?;
        }
        Ok(false)
    }

    /// `doing` is how far the VM has come.
    fn timeout(&self, doing: &str) -> End {
        self.lost(&format!(
            "the VM was not ready within {} seconds, it was still {doing}",
            START_TIMEOUT.as_secs()
        ))
    }

    /// `details` come from the VM, and can contain anything. So they do not get into the log.
    fn lost_because(&self, message: &str, details: &str) -> End {
        warn!("{message}");
        self.described(&format!("{message}: {details}"))
    }

    fn lost(&self, message: &str) -> End {
        warn!("{message}");
        self.described(message)
    }

    /// With what the VM has written
    fn described(&self, message: &str) -> End {
        End::VmLost(match self.console.text().as_str() {
            "" => anyhow!("{message}"),
            log => anyhow!("{message}. This is what it has written:\n{log}"),
        })
    }
}

/// Shows whether the user is logged in to the VM of this run: ssh creates this file once that has succeeded.
pub fn login(run: &Run) -> PathBuf {
    run.path().join(LOGIN)
}

/// What a script at the end has done.
struct Finished {
    /// Whether it has succeeded, or why it did not come to an end
    status: Result<bool>,
    /// Also what it has printed before it was given up
    output: Vec<u8>,
}

/// Why something is not stored
const TOO_LONG: &str = "the VM has not finished in time";

/// Makes the disk of a stopped VM ready to be kept. `check` fails if the user does not want to wait. The work
/// goes on by itself then, but can do no harm, because the disk has no other name yet.
pub fn store_disk<E: From<Error>>(
    disk: &Path,
    signals: &Signals,
    check: impl FnMut() -> Result<(), E>,
) -> Result<(), E> {
    let disk = disk.to_owned();
    let store = move || -> Result<()> {
        hotdesk_disk::finish(&disk)?;
        // After a power failure, there must not be a finished name with half the content.
        File::open(disk)?.sync_all()?;
        Ok(())
    };
    Ok(wait_for(store, signals, check)?.context("cannot store the disk")?)
}

/// Fails if a stored disk cannot be kept. `what` is what the user calls it.
pub fn check_clean(disk: &Path, what: &str) -> Result<()> {
    ensure!(
        hotdesk_disk::is_clean(disk)?,
        "the VM has left {what} in a bad state"
    );
    Ok(())
}

/// Runs something in the background until it is done, or `check` fails.
fn wait_for<T: Send + 'static, E: From<Error>>(
    work: impl FnOnce() -> T + Send + 'static,
    signals: &Signals,
    mut check: impl FnMut() -> Result<(), E>,
) -> Result<T, E> {
    let work = spawn(work);
    while !work.is_finished() {
        check()?;
        signals.wait(None::<&File>, Some(Instant::now() + STORING_INTERVAL))?;
    }
    check()?;
    Ok(work.join().map_err(|_| anyhow!("the work has failed"))?)
}

/// Reads until the end or the limit in the background. After that, whoever writes gets an error, so an
/// endless output cannot fill the host.
fn read(pipe: Option<impl Read + Send + 'static>, limit: u64) -> JoinHandle<Vec<u8>> {
    spawn(move || {
        let mut content = Vec::new();
        // What was read so far is still useful after an error.
        let _ = pipe.map(|pipe| pipe.take(limit).read_to_end(&mut content));
        content
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{io::repeat, sync::mpsc::channel};

    #[test]
    fn endless_output_is_cut_off() {
        assert_eq!(read(Some(repeat(1)), 1000).join().unwrap().len(), 1000);
    }

    #[test]
    fn a_forced_exit_ends_the_wait() {
        let signals = Signals::for_tests();
        let check = || signals.check_over();
        assert_eq!(wait_for(|| 5, &signals, check).unwrap(), 5);

        // This work never ends by itself.
        let (sender, receiver) = channel::<()>();
        signals.force_exit();
        let work = move || receiver.recv();
        assert!(wait_for(work, &signals, check).is_err());
        drop(sender);
        // From now on, nothing waits any more.
        assert!(wait_for(|| 7, &signals, check).is_err());
    }
}

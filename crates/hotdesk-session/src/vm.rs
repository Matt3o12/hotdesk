//! The running VM, and what can happen while waiting for it.

use std::{
    ffi::OsStr,
    fs::{self, File},
    io::Read,
    os::{fd::OwnedFd, unix::process::CommandExt},
    path::{Path, PathBuf},
    process::{Child, ExitStatus, Stdio},
    thread::{JoinHandle, sleep, spawn},
    time::{Duration, Instant},
};

use anyhow::{Context, Error, Result, anyhow, bail, ensure};
use hotdesk_notice::notice;
use hotdesk_rules::{Finish, Plan};
use hotdesk_run::Run;
use hotdesk_setup::Saved;
use hotdesk_ssh::Connection;
use rustix::process::{Pid, Signal, kill_process};

use crate::{START_TIMEOUT, console::Console, ports::Open, signals::Signals};

/// How ssh reports its own errors.
const SSH_ERROR: u8 = 255;

/// How long to look for the reason when the connection is lost.
const LOST_TIMEOUT: Duration = Duration::from_secs(2);

/// How long to wait for the end of what a VM has written whose process is gone.
const LAST_OUTPUT_TIMEOUT: Duration = Duration::from_secs(1);

/// How long the VM may take to finish writing to folders of the host. Usually this is a matter of
/// milliseconds.
const FLUSH_TIMEOUT: Duration = Duration::from_secs(10);

/// How long the VM may take to stop everything that still runs and to finish writing to the disk with the
/// caches. After a large build, that can be a lot.
const SAVE_TIMEOUT: Duration = Duration::from_secs(120);

/// How long the VM may take for each [`Finish`]. The user can end the wait at any time.
const FINISH_TIMEOUT: Duration = Duration::from_secs(120);

/// How long the process of a killed VM may take to end if there are caches to save. On a busy computer, one with much
/// memory can need a while, and giving up loses them.
const CACHES_KILL_TIMEOUT: Duration = Duration::from_secs(30);

/// The user is told if saving the caches takes longer.
const NOTICEABLE: Duration = Duration::from_secs(1);

/// How long the VM may take to answer a question at the end of a session. The user waits for this, and an
/// agent could have replaced what the VM looks at with something that never ends.
const ANSWER_TIMEOUT: Duration = Duration::from_secs(3);

/// How often to look whether the host has stored the disk.
const STORING_INTERVAL: Duration = Duration::from_millis(5);

/// How long the VM may take to store what it still has in memory, and to shut down.
const SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(120);

/// More than the setup of a VM has to say if it succeeds. Usually, that is nothing.
const MAX_WARNINGS: usize = 10;

/// More than a VM has to say about its disk.
const MAX_RESULT: u64 = 16 << 20;

/// The same for the reason if it could not finish.
const MAX_ERRORS: u64 = 1 << 16;

/// More than the answer to a question at the end of a session needs.
const MAX_ANSWER: u64 = 1 << 10;

/// Why a session has ended. It also tells whether the VM can still be used, for example to finish
/// writing to folders of the host.
#[derive(Debug)]
pub enum End {
    /// The program has ended by itself. The VM still runs.
    Program(u8),
    /// The user wants to stop. The VM still runs if it was ready.
    Stopped,
    /// The VM has stopped, was restarted, or cannot be reached.
    VmLost(Error),
}

impl From<Error> for End {
    fn from(error: Error) -> Self {
        Self::VmLost(error)
    }
}

/// A disk of this session that later ones get again
pub struct CacheDisk {
    pub path: PathBuf,
}

/// Everything here returns early if the session cannot go on.
pub struct Vm<'a> {
    pub console: Console,
    pub run: Run,
    pub signals: &'a Signals,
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
        if self.signals.wait(self.console.reader(), deadline)? {
            self.console.read();
        }
        if self.signals.stop().is_some() {
            return Err(End::Stopped);
        }
        if let Some(status) = self.run.vm_exit()? {
            // The process is gone, so this ends, unless the system cannot end one of its helpers.
            let end = Instant::now() + LAST_OUTPUT_TIMEOUT;
            while self.console.reader().is_some() && Instant::now() < end {
                if self.signals.wait(self.console.reader(), Some(end))? {
                    self.console.read();
                }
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

    pub fn wait_until_ready(&mut self, deadline: Instant) -> Result<(), End> {
        while !self.console.is_ready() {
            self.wait(Some(deadline))?;
            if Instant::now() >= deadline {
                return Err(self.timeout());
            }
        }
        Ok(())
    }

    /// Writes files and mounts folders in the VM.
    pub fn set_up(&mut self, plan: &Plan, root: &Connection, deadline: Instant) -> Result<(), End> {
        let setup = hotdesk_setup::setup(plan);
        // With files instead of pipes, nobody has to wait for the other side.
        let input = self.run.path().join("setup");
        let log = self.run.path().join("setup.log");
        fs::write(&input, setup.input).context("cannot store files for the VM")?;
        let opened = File::open(&input).context("cannot store files for the VM")?;
        // It can contain secrets, which should not stay behind if hotdesk is killed.
        fs::remove_file(&input).context("cannot store files for the VM")?;
        let mut client = Client(
            root.script(&setup.command)
                .stdin(opened)
                .stdout(Stdio::null())
                .stderr(File::create(&log).context("cannot store files for the VM")?)
                .spawn()
                .context("cannot run ssh")?,
        );
        loop {
            if let Some(status) = client.exit()? {
                let messages = fs::read(&log).unwrap_or_default();
                let messages = String::from_utf8_lossy(&messages);
                if status.success() {
                    for warning in messages.lines().take(MAX_WARNINGS) {
                        notice(warning);
                    }
                    return Ok(());
                }
                return Err(self.lost(&format!("cannot set up the VM: {}", messages.trim())));
            }
            self.wait(Some(deadline))?;
            if Instant::now() >= deadline {
                return Err(self.timeout());
            }
        }
    }

    /// Runs a script as root and returns what it writes. It has to succeed.
    pub fn ask(&mut self, root: &Connection, script: &str) -> Result<Vec<u8>, End> {
        let deadline = Instant::now() + SHUTDOWN_TIMEOUT;
        let mut client = Client(
            root.script(script.as_ref())
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .context("cannot run ssh")?,
        );
        let answer = read(client.0.stdout.take(), MAX_RESULT + 1);
        let errors = read(client.0.stderr.take(), MAX_ERRORS);
        let status = loop {
            if let Some(status) = client.exit()? {
                break status;
            }
            self.wait(Some(deadline))?;
            if Instant::now() >= deadline {
                return Err(self.lost("the VM takes too long to finish"));
            }
        };
        // Both end with ssh.
        let answer = answer.join().unwrap_or_default();
        let errors = errors.join().unwrap_or_default();
        if answer.len() as u64 > MAX_RESULT {
            return Err(anyhow!("the VM has too much to say about its disk").into());
        }
        if !status.success() {
            return Err(self.lost(&format!(
                "the VM could not finish: {}",
                String::from_utf8_lossy(&errors).trim()
            )));
        }
        Ok(answer)
    }

    /// Shuts the VM down, so that its disk can be used again.
    pub fn shut_down(&mut self, root: &Connection, script: &str) -> Result<(), End> {
        self.ask(root, script)?;
        let mut client = Client(
            root.script("systemctl --no-block poweroff".as_ref())
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .context("cannot run ssh")?,
        );
        let deadline = Instant::now() + SHUTDOWN_TIMEOUT;
        loop {
            // It does not matter how the connection ends, only that the VM does.
            client.exit()?;
            if let Some(status) = self.run.vm_exit()? {
                if status.success() {
                    return Ok(());
                }
                return Err(self.lost(&format!("the VM has stopped ({status})")));
            }
            if Instant::now() >= deadline {
                return Err(self.lost("the VM does not shut down"));
            }
            if self.signals.wait(self.console.reader(), Some(deadline))? {
                self.console.read();
            }
            if self.signals.stop().is_some() {
                return Err(End::Stopped);
            }
            if self.console.is_crashed() || self.console.is_restarted() {
                return Err(self.lost("the VM has crashed while it was shutting down"));
            }
        }
    }

    /// Lets the VM finish writing to folders of the host. Fails if it has not confirmed that. Returns what has something
    /// to do after that.
    pub fn flush<'a>(&mut self, plan: &'a Plan, root: &Connection) -> Result<Vec<&'a Finish>> {
        let script = hotdesk_setup::flush(plan);
        let result = self.finish(&script, root, FLUSH_TIMEOUT, None)?;
        ensure!(result.status?, "the VM could not store your folders");
        Ok(hotdesk_setup::needed(plan, &result.output))
    }

    /// Fails if not everything is done.
    pub fn finish_part(&mut self, part: &Finish, root: &Connection) -> Result<()> {
        let mut slow = Slow::new(part.title);
        let script = part.script.as_ref();
        let result = self.finish(script, root, FINISH_TIMEOUT, Some(&mut slow))?;
        let is_done = result.status?;
        let output = String::from_utf8_lossy(&result.output);
        if let Some(reason) = output.lines().last() {
            bail!("{reason}");
        }
        ensure!(is_done, "the VM could not finish it");
        Ok(())
    }

    /// Runs a script that finds something out at the end, and returns what it prints if it succeeds. Only fails if
    /// the user does not want to wait.
    pub fn answer(&mut self, script: &OsStr, root: &Connection) -> Option<Result<Vec<u8>>> {
        let result = self.finish(script, root, ANSWER_TIMEOUT, None);
        if let Ok(Finished {
            status: Ok(true),
            output,
        }) = result
        {
            return Some(Ok(output));
        }
        self.signals.check_over().err().map(Err)
    }

    /// Stops everything in the VM, and then the VM itself. `keep` receives each of the disks with caches that has
    /// changed, with its position. Returns those that are lost, because they are not complete, or because the user does
    /// not want to wait. `title` is what the user calls all of them.
    pub fn save_caches(
        &mut self,
        plan: &Plan,
        root: &Connection,
        disks: &[CacheDisk],
        title: &str,
        keep: &dyn Fn(usize, &Path) -> Result<()>,
    ) -> Result<Vec<(usize, Error)>> {
        let mut slow = Slow::new(title);
        let script = hotdesk_setup::save_caches(plan);
        let result = self.finish(&script, root, SAVE_TIMEOUT, Some(&mut slow))?;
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
        let stopped = self.run.stop_vm_within(CACHES_KILL_TIMEOUT, &mut || {
            slow.check();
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
            let stored = store_disk(&disk.path, self.signals, || {
                slow.check();
                self.signals.check_over()
            });
            let kept = stored.and_then(|()| {
                ensure!(
                    hotdesk_disk::is_clean(&disk.path)?,
                    "the VM has left their disk in a bad state"
                );
                keep(position, &disk.path)
            });
            lost.extend(kept.err().map(|error| (position, error)));
        }
        Ok(lost)
    }

    /// Runs a script as root after the program has ended. This also happens after a signal. Only a
    /// forced exit ends it early, and then this fails.
    fn finish(
        &mut self,
        script: &OsStr,
        root: &Connection,
        timeout: Duration,
        mut slow: Option<&mut Slow>,
    ) -> Result<Finished> {
        let deadline = Instant::now() + timeout;
        let mut client = Client(
            root.script(script)
                // Ctrl-C in the terminal should not end it.
                .process_group(0)
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::null())
                .spawn()?,
        );
        let output = read(client.0.stdout.take(), MAX_ANSWER);
        let status = loop {
            self.signals.check_over()?;
            if let Some(status) = client.exit()? {
                break Ok(status.success());
            }
            if Instant::now() >= deadline {
                break Err(anyhow!(
                    "the VM has not finished within {} seconds",
                    timeout.as_secs()
                ));
            }
            let wake = slow.as_mut().and_then(|slow| slow.check());
            let wake = wake.map_or(deadline, |wake| wake.min(deadline));
            if self.signals.wait(self.console.reader(), Some(wake))? {
                self.console.read();
            }
            if self.run.vm_exit()?.is_some() {
                break Err(anyhow!("the VM has stopped"));
            }
            if self.console.is_crashed() {
                break Err(anyhow!("the VM has crashed"));
            }
            if self.console.is_restarted() {
                break Err(anyhow!("the VM was restarted"));
            }
        };
        // The output ends with ssh.
        drop(client);
        let output = output.join().unwrap_or_default();
        Ok(Finished { status, output })
    }

    /// The file `login` exists once the login has succeeded, which has to happen before the
    /// deadline.
    pub fn wait_for_program(
        &mut self,
        client: &mut Client,
        connection: &Connection,
        login: &Path,
        deadline: Instant,
    ) -> Result<End, End> {
        let mut deadline = Some(deadline);
        let status = loop {
            if let Some(status) = client.exit()? {
                break status;
            }
            self.wait(deadline)?;
            // Whether the login has succeeded only matters when time is up.
            if deadline.is_some_and(|deadline| Instant::now() >= deadline) {
                if !login.exists() {
                    return Err(self.timeout());
                }
                deadline = None;
            }
        };

        let status = status
            .code()
            .and_then(|code| u8::try_from(code).ok())
            .context("ssh was stopped by a signal")?;
        if status != SSH_ERROR {
            return Ok(End::Program(status));
        }
        if !login.exists() {
            return Err(self.lost("cannot log in to the VM"));
        }
        if self.has_ended(connection)? {
            return Ok(End::Program(status));
        }
        Err(self.lost("the connection to the VM was lost, which ends the session"))
    }

    /// Whether the program has ended by itself with the status that ssh uses for its errors.
    /// Fails with the reason if the VM is about to stop.
    fn has_ended(&mut self, connection: &Connection) -> Result<bool, End> {
        let deadline = Instant::now() + LOST_TIMEOUT;
        let mut check = Client(
            connection
                .check_ended()
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .context("cannot run ssh")?,
        );
        while Instant::now() < deadline {
            if check.exit()?.is_some_and(|status| status.success()) {
                return Ok(true);
            }
            self.wait(Some(deadline))?;
        }
        Ok(false)
    }

    fn timeout(&self) -> End {
        self.lost(&format!(
            "the VM was not ready within {} seconds",
            START_TIMEOUT.as_secs()
        ))
    }

    fn lost(&self, message: &str) -> End {
        End::VmLost(match self.console.text().as_str() {
            "" => anyhow!("{message}"),
            log => anyhow!("{message}. This is what it has written:\n{log}"),
        })
    }
}

/// What a script at the end has done.
struct Finished {
    /// Whether it has succeeded, or why it did not come to an end
    status: Result<bool>,
    /// Also what it has printed before it was given up
    output: Vec<u8>,
}

/// Tells the user once if saving the caches takes long.
struct Slow {
    title: String,
    start: Instant,
    is_mentioned: bool,
}

impl Slow {
    fn new(title: &str) -> Self {
        Self {
            title: title.to_owned(),
            start: Instant::now(),
            is_mentioned: false,
        }
    }

    /// Returns when to call this again.
    fn check(&mut self) -> Option<Instant> {
        if self.is_mentioned {
            return None;
        }
        let time = self.start + NOTICEABLE;
        if Instant::now() < time {
            return Some(time);
        }
        self.is_mentioned = true;
        notice(format!(
            "saving {} takes a moment. Ctrl-C shows what is lost by quitting",
            self.title
        ));
        None
    }
}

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

/// The local end of the connection. Dropping it stops the process.
pub struct Client(pub Child);

impl Client {
    /// The result if the process has ended.
    fn exit(&mut self) -> Result<Option<ExitStatus>> {
        Ok(self.0.try_wait()?)
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        // Give ssh the chance to restore the terminal. Do not count on it: it may be suspended.
        let Some(pid) = i32::try_from(self.0.id()).ok().and_then(Pid::from_raw) else {
            return;
        };
        let end = Instant::now() + Duration::from_millis(500);
        while let Ok(None) = self.0.try_wait() {
            if Instant::now() > end {
                let _ = self.0.kill();
                let _ = self.0.wait();
                return;
            }
            let _ = kill_process(pid, Signal::TERM);
            sleep(Duration::from_millis(5));
        }
    }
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

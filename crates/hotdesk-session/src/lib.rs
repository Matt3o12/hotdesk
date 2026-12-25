//! One session: start a VM, connect the terminal to a program in it, delete the VM.

mod console;
mod signals;

use std::{
    ffi::OsString,
    fs::{self, File},
    os::unix::process::CommandExt,
    path::{Path, PathBuf},
    process::{Child, ExitStatus, Stdio},
    thread::sleep,
    time::{Duration, Instant},
};

use anyhow::{Context, Error, Result, anyhow, ensure};
use hotdesk_disk::{Progress, Template};
use hotdesk_notice::notice;
use hotdesk_rules::{Access, Mount, Plan, USER};
use hotdesk_run::{Run, remove_dead};
use hotdesk_ssh::{Connection, Program};
use hotdesk_terminal::Terminal;
use hotdesk_vm::{Backend, Channel, Direction, Machine, Share};
use rustix::process::{Pid, Signal, kill_process};

use crate::{console::Console, signals::Signals};

// What the image promises, see nix/vm-image/default.nix.
const SSH_PORT: u32 = 22;
const CLOCK_PORT: u32 = 1024;
const PROXY_PORT: u32 = 1080;
/// With less, the system in the VM does not start reliably.
const MIN_MEMORY_MIB: u64 = 128;

/// From the start of the VM until the login has succeeded. Usually this takes less than half a
/// second, but the host may be busy.
const START_TIMEOUT: Duration = Duration::from_secs(30);

/// Size of the VM's disk. More than the host has is fine, because it only uses space for what
/// is written.
const DISK_SIZE: u64 = 64 << 30;

/// How ssh reports its own errors.
const SSH_ERROR: u8 = 255;

/// How long to look for the reason when the connection is lost.
const LOST_TIMEOUT: Duration = Duration::from_secs(2);

/// How long the VM may take to finish writing to folders of the host. Usually this is a matter of
/// milliseconds.
const FLUSH_TIMEOUT: Duration = Duration::from_secs(10);

/// Everything a session needs to know.
pub struct Setup<'a> {
    pub backend: &'a dyn Backend,
    pub tools: Tools,
    /// Folder for everything that hotdesk stores.
    pub cache: PathBuf,
    pub kernel: PathBuf,
    /// Folder with the system disk and the kernel command line that belongs to it.
    pub image: PathBuf,
    pub cpus: u32,
    pub memory_mib: u64,
    /// What to run in the VM.
    pub command: Vec<OsString>,
    /// Where to run it, a path in the VM.
    pub current: PathBuf,
    /// What the VM receives from the host.
    pub plan: &'a Plan,
}

/// Programs on the host.
#[derive(Debug)]
pub struct Tools {
    pub ssh: PathBuf,
    pub connect: PathBuf,
    pub resize2fs: PathBuf,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    /// The exit status of the program in the VM.
    Exited(u8),
    /// A signal asked hotdesk to end. Everything is cleaned up.
    Stopped(i32),
}

/// Why a session has ended. It also tells whether the VM can still be used, for example to finish
/// writing to folders of the host.
#[derive(Debug)]
enum End {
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

/// What is known about a session, also if it has failed.
#[derive(Debug, Default)]
struct State {
    /// The program has started, or was about to.
    connected: bool,
    /// The VM did not confirm that everything is stored in the folders of the host.
    unsaved: bool,
}

/// Returns when the VM is gone.
pub fn run(setup: &Setup) -> Result<Outcome> {
    let signals = Signals::register()?;
    let terminal = Terminal::save();
    let mut state = State::default();
    let result = run_in_vm(setup, &signals, &terminal, &mut state);

    let stopped = signals.stop();
    let ended_by_itself = matches!(result, Ok(End::Program(_))) && stopped.is_none();
    if state.connected && !ended_by_itself {
        terminal.reset();
    } else {
        terminal.restore();
    }
    if state.unsaved {
        notice(
            "the VM did not confirm that everything is stored. What programs have written last \
             may be missing in your folders",
        );
    }
    if let Some(signal) = stopped {
        // Errors are only a consequence.
        return Ok(Outcome::Stopped(signal));
    }
    match result? {
        End::Program(status) => Ok(Outcome::Exited(status)),
        End::VmLost(error) => Err(error),
        End::Stopped => Err(anyhow!("interrupted")),
    }
}

fn run_in_vm(
    setup: &Setup,
    signals: &Signals,
    terminal: &Terminal,
    state: &mut State,
) -> Result<End> {
    ensure!(
        setup.memory_mib >= MIN_MEMORY_MIB,
        "the VM needs at least {MIN_MEMORY_MIB} MB of memory"
    );
    let stopped = || signals.stop().is_some();
    let runs = setup.cache.join("runs");
    if let Err(error) = remove_dead(&runs, &stopped)
        && !stopped()
    {
        // This does not affect a new VM.
        notice(format!("{error:#}"));
    }
    let mut run = Run::create(&runs, &stopped)?;
    let folder = run.path().to_owned();

    // Only the user can open the folder, so nothing but this VM uses the proxy.
    let network = folder.join("net.sock");
    let machine = Machine {
        kernel: setup.kernel.clone(),
        cmdline: read_cmdline(&setup.image)?,
        cpus: setup.cpus,
        memory_mib: setup.memory_mib,
        disk: folder.join("root.img"),
        channels: vec![
            Channel {
                direction: Direction::ToVm,
                port: SSH_PORT,
                socket: folder.join("ssh.sock"),
            },
            Channel {
                direction: Direction::ToHost,
                port: PROXY_PORT,
                socket: network.clone(),
            },
        ],
        shares: shares(setup.plan),
        clock_port: Some(CLOCK_PORT),
    };
    let connection = Connection {
        ssh: setup.tools.ssh.clone(),
        connect: setup.tools.connect.clone(),
        socket: folder.join("ssh.sock"),
        user: USER.into(),
    };
    let program = Program {
        command: setup.command.clone(),
        folder: Some(setup.current.clone()),
        environment: setup.plan.variables.clone(),
        terminal: terminal.is_interactive(),
    };
    let login = folder.join("connected");
    // Both can fail because of what the user has asked for. Find out before the slow part.
    let launch = setup.backend.command(&machine)?;
    let mut ssh_command = connection.command(&program, &login)?;

    let root = Connection {
        user: "root".into(),
        ..connection.clone()
    };

    let template = Template {
        folder: setup.cache.join("templates"),
        image: setup.image.join("root.img"),
        size: DISK_SIZE,
        resize2fs: &setup.tools.resize2fs,
    };
    template.clone_to(
        &machine.disk,
        &Progress {
            preparing: &|| notice("preparing the disk for new VMs, once per version"),
            stopped: &stopped,
        },
    )?;

    hotdesk_proxy::start(&network).context("cannot provide a network for the VM")?;
    let deadline = Instant::now() + START_TIMEOUT;
    let mut vm = Vm {
        console: Console::new(run.start_vm(&launch.command)?),
        run,
        signals,
    };
    if let Err(end) = vm
        .wait_until_ready(deadline)
        .and_then(|()| vm.set_up(setup.plan, &root, deadline))
    {
        return Ok(end);
    }

    let mut client = Client(
        ssh_command
            .spawn()
            .with_context(|| format!("cannot run {}", setup.tools.ssh.display()))?,
    );
    let end = vm
        .wait_for_program(&mut client, &connection, &login, deadline)
        .unwrap_or_else(|end| end);
    state.connected = login.exists();
    // The program can write until its connection ends.
    drop(client);
    state.unsaved = state.connected
        && match end {
            End::Program(_) | End::Stopped => !vm.flush(setup.plan, &root).unwrap_or(false),
            End::VmLost(_) => true,
        };
    Ok(end)
}

fn shares(plan: &Plan) -> Vec<Share> {
    let share = |(position, mount): (usize, &Mount)| Share {
        tag: hotdesk_setup::tag(position),
        folder: mount.source.clone(),
        read_only: mount.access != Access::Writable,
    };
    plan.mounts.iter().enumerate().map(share).collect()
}

/// The running VM, and what can happen while waiting for it.
struct Vm<'a> {
    console: Console,
    run: Run,
    signals: &'a Signals,
}

impl Vm<'_> {
    /// Waits until something happens or the deadline has passed. Fails if the session cannot go
    /// on.
    ///
    /// A crash or a reboot does not stop the VM: it starts again in the same process, and
    /// connections to it hang.
    fn wait(&mut self, deadline: Option<Instant>) -> Result<(), End> {
        if self.signals.wait(self.console.reader(), deadline)? {
            self.console.read();
        }
        if self.signals.stop().is_some() {
            return Err(End::Stopped);
        }
        if let Some(status) = self.run.vm_exit()? {
            // The process is gone, so this ends.
            while self.console.reader().is_some() {
                self.console.read();
            }
            return Err(self.lost(&format!("the VM has stopped ({status})")));
        }
        if self.console.is_crashed() {
            return Err(self.lost("the VM has crashed"));
        }
        if self.console.is_restarted() {
            return Err(self.lost("the VM was restarted, which ends the session"));
        }
        Ok(())
    }

    fn wait_until_ready(&mut self, deadline: Instant) -> Result<(), End> {
        while !self.console.is_ready() {
            self.wait(Some(deadline))?;
            if Instant::now() >= deadline {
                return Err(self.timeout());
            }
        }
        Ok(())
    }

    /// Writes files and mounts folders in the VM.
    fn set_up(&mut self, plan: &Plan, root: &Connection, deadline: Instant) -> Result<(), End> {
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
                if status.success() {
                    return Ok(());
                }
                let reason = fs::read(&log).unwrap_or_default();
                return Err(self.lost(&format!(
                    "cannot set up the VM: {}",
                    String::from_utf8_lossy(&reason).trim()
                )));
            }
            self.wait(Some(deadline))?;
            if Instant::now() >= deadline {
                return Err(self.timeout());
            }
        }
    }

    /// Lets the VM finish writing to folders of the host, and returns whether it has done so. This
    /// also happens after a signal. Only a second one ends it early.
    fn flush(&mut self, plan: &Plan, root: &Connection) -> Result<bool> {
        let deadline = Instant::now() + FLUSH_TIMEOUT;
        let mut client = Client(
            root.script(&hotdesk_setup::flush(plan))
                // Ctrl-C in the terminal should not end it.
                .process_group(0)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()?,
        );
        let mut is_stopping = self.signals.stop().is_some();
        self.signals.is_impatient();
        while Instant::now() < deadline {
            if self.signals.is_impatient() {
                if is_stopping {
                    return Ok(false);
                }
                is_stopping = true;
            }
            if let Some(status) = client.exit()? {
                return Ok(status.success());
            }
            if self.signals.wait(self.console.reader(), Some(deadline))? {
                self.console.read();
            }
            if self.run.vm_exit()?.is_some()
                || self.console.is_crashed()
                || self.console.is_restarted()
            {
                return Ok(false);
            }
        }
        Ok(false)
    }

    /// The file `login` exists once the login has succeeded, which has to happen before the
    /// deadline.
    fn wait_for_program(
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

/// The local end of the connection. Dropping it stops the process.
struct Client(Child);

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

fn read_cmdline(image: &Path) -> Result<String> {
    let path = image.join("cmdline");
    let text =
        fs::read_to_string(&path).with_context(|| format!("cannot read {}", path.display()))?;
    Ok(text.trim().to_owned())
}

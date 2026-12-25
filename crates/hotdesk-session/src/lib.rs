//! One session: start a VM, connect the terminal to a program in it, delete the VM. Or a VM that only
//! prepares its own disk for later sessions.

mod console;
mod signals;
mod vm;

use std::{
    ffi::{OsStr, OsString},
    fmt, fs,
    io::{IsTerminal, stderr},
    os::fd::AsFd,
    path::{Path, PathBuf},
    process::Stdio,
    time::{Duration, Instant},
};

use anyhow::{Context, Error, Result, anyhow, ensure};
use hotdesk_disk::{Progress, Template};
use hotdesk_notice::notice;
use hotdesk_rules::{Access, Mount, Plan, USER};
use hotdesk_run::{Run, remove_dead};
use hotdesk_ssh::{Connection, Program};
use hotdesk_terminal::Terminal;
use hotdesk_vm::{Backend, Channel, Direction, Disk, Launch, Machine, Share};
use rustix::termios::tcgetwinsize;

use crate::signals::Patience;
pub use crate::signals::Signals;
use crate::{
    console::Console,
    vm::{Client, End, Vm, store_disk},
};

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

/// Everything a session needs to know.
#[derive(Clone)]
pub struct Setup<'a> {
    pub backend: &'a dyn Backend,
    pub tools: Tools,
    /// Folder for everything that hotdesk stores.
    pub cache: PathBuf,
    pub kernel: PathBuf,
    /// Folder with the system disk and the kernel command line that belongs to it.
    pub image: PathBuf,
    /// A disk that [`prepare`] has made from the same image. Otherwise, the VM starts with the image.
    pub prepared: Option<PathBuf>,
    pub cpus: u32,
    pub memory_mib: u64,
    /// Whether the VM can run VMs of its own.
    pub nested: bool,
    /// How the VM recognises the platform's translator for programs of `x86_64`, if it gets that.
    pub translator: Option<&'static str>,
    /// What to run in the VM.
    pub command: Vec<OsString>,
    /// Where to run it, a path in the VM.
    pub current: PathBuf,
    /// What the VM receives from the host.
    pub plan: &'a Plan,
    /// Something to find out at the end.
    pub question: Option<Question<'a>>,
    /// The disk for the caches in the plan. It is not used if there are none.
    pub caches: Option<Caches<'a>>,
}

/// Where the disk with the caches comes from and goes to.
#[derive(Clone)]
pub struct Caches<'a> {
    /// Creates the disk at this path.
    pub open: &'a dyn Fn(&Path) -> Result<()>,
    /// Receives the disk at the end and moves it, if the session has changed something. The VM is gone by
    /// then, and the disk is complete and stored for certain. It is deleted if it is not moved.
    pub keep: &'a dyn Fn(&Path) -> Result<()>,
}

/// A script that runs in the VM after the program has ended. The agent has controlled the VM until then,
/// so it can choose the answer.
#[derive(Clone)]
pub struct Question<'a> {
    pub script: &'a OsStr,
    /// Receives what the script prints if it succeeds, up to a small limit. The VM is gone by then, and
    /// the terminal can be used for messages.
    pub answer: &'a dyn Fn(&[u8]),
}

/// What to do with a VM that prepares its own disk.
pub struct Preparation<'a> {
    /// A second disk for the VM. It gets a clone.
    pub other_disk: Option<PathBuf>,
    /// The program leaves this file in the VM if it succeeds.
    pub result: &'a str,
    /// A script for the VM's root, after the program has succeeded.
    pub finish: &'a str,
    /// Receives the disk after the VM has shut down, and the content of the file. The disk is deleted
    /// if it is not moved.
    pub keep: &'a dyn Fn(&Path, &[u8]) -> Result<()>,
}

/// Programs on the host.
#[derive(Debug, Clone)]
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

/// What is known about a session, also if it has failed.
#[derive(Debug, Default)]
struct State {
    /// The program has started, or was about to.
    connected: bool,
    /// The VM did not confirm that everything is stored in the folders of the host.
    unsaved: bool,
    /// What the VM says to the question at the end.
    answer: Option<Vec<u8>>,
    /// Why the caches of this session are lost.
    lost_caches: Option<Error>,
    /// The terminal belongs to hotdesk again.
    has_left: bool,
}

impl State {
    /// Puts the terminal in order once the program does not use it any more.
    fn leave(&mut self, terminal: &Terminal, ended_by_itself: bool) {
        if self.has_left {
            return;
        }
        self.has_left = true;
        if self.connected && !ended_by_itself {
            terminal.reset();
        } else {
            terminal.restore();
        }
    }
}

impl Setup<'_> {
    /// How the disk for new VMs is made. It is only made when it is needed.
    fn template(&self) -> Template<'_> {
        template(&self.cache, &self.image, &self.tools)
    }
}

fn template<'a>(cache: &Path, image: &Path, tools: &'a Tools) -> Template<'a> {
    Template {
        folder: cache.join("templates"),
        image: image.join("root.img"),
        size: DISK_SIZE,
        resize2fs: &tools.resize2fs,
    }
}

/// Stands for the system that new VMs have. A prepared disk only fits as long as this is the same.
pub fn system(cache: &Path, image: &Path, tools: &Tools) -> Result<String> {
    template(cache, image, tools).id()
}

/// The prepared disk of a [`Setup`] was deleted before the VM could start. Nothing has happened yet, so
/// another one can be used.
#[derive(Debug)]
pub struct DiskGone;

impl fmt::Display for DiskGone {
    fn fmt(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
        formatter.write_str("the prepared disk was deleted")
    }
}

impl std::error::Error for DiskGone {}

/// Runs a program for the user. Fails with [`DiskGone`] if that is the reason. Returns when the VM is gone.
pub fn run(setup: &Setup, signals: &Signals) -> Result<Outcome> {
    let terminal = Terminal::save();
    let mut state = State::default();
    let result = run_in_vm(setup, signals, &terminal, &mut state);

    let ended_by_itself = matches!(result, Ok(End::Program(_))) && signals.stop().is_none();
    state.leave(&terminal, ended_by_itself);
    if state.unsaved {
        notice(
            "the VM did not confirm that everything is stored. What programs have written last \
             may be missing in your folders",
        );
    }
    if let Some(reason) = &state.lost_caches {
        notice(format!(
            "the caches of this session are not saved: {reason:#}. The next one starts with those from \
             before"
        ));
    }
    if let (Some(question), Some(answer)) = (&setup.question, &state.answer) {
        (question.answer)(answer);
    }
    outcome(result, signals)
}

/// Runs a program that changes the VM's own disk, which is kept if this succeeds. What the program
/// writes goes to standard error, and it gets no input.
pub fn prepare(setup: &Setup, preparation: &Preparation, signals: &Signals) -> Result<Outcome> {
    let terminal = Terminal::save();
    let result = prepare_in_vm(setup, preparation, signals);
    terminal.restore();
    outcome(result, signals)
}

fn outcome(result: Result<End>, signals: &Signals) -> Result<Outcome> {
    if let Some(signal) = signals.stop() {
        // Errors are only a consequence.
        return Ok(Outcome::Stopped(signal));
    }
    match result? {
        End::Program(status) => Ok(Outcome::Exited(status)),
        End::VmLost(error) => Err(error),
        End::Stopped => Err(anyhow!("interrupted")),
    }
}

/// A disk besides that of the system.
struct Extra<'a> {
    /// The name of its file
    file: &'static str,
    serial: Option<&'static str>,
    create: &'a dyn Fn(&Path) -> Result<()>,
}

/// Fails if this is too little for any VM. The computer can also have less than a VM should get, which its backend finds
/// out.
pub fn check_memory(mib: u64) -> Result<()> {
    ensure!(
        mib >= MIN_MEMORY_MIB,
        "the VM needs at least {MIN_MEMORY_MIB} MB of memory"
    );
    Ok(())
}

/// A VM that is about to start, with everything that can fail before that.
struct Prestart {
    run: Run,
    launch: Launch,
    connection: Connection,
    root: Connection,
}

impl Prestart {
    fn new(setup: &Setup, extra: Option<&Extra>, signals: &Signals) -> Result<Self> {
        check_memory(setup.memory_mib)?;
        let stopped = || signals.stop().is_some();
        let runs = setup.cache.join("runs");
        if let Err(error) = remove_dead(&runs, &stopped)
            && !stopped()
        {
            // This does not affect a new VM.
            notice(format!("{error:#}"));
        }
        let run = Run::create(&runs, &stopped)?;
        let folder = run.path();

        let mut disks = vec![Disk {
            path: folder.join("root.img"),
            serial: None,
        }];
        disks.extend(extra.map(|extra| Disk {
            path: folder.join(extra.file),
            serial: extra.serial,
        }));
        let machine = Machine {
            kernel: setup.kernel.clone(),
            cmdline: read_cmdline(&setup.image)?,
            cpus: setup.cpus,
            memory_mib: setup.memory_mib,
            disks,
            channels: vec![
                Channel {
                    direction: Direction::ToVm,
                    port: SSH_PORT,
                    socket: folder.join("ssh.sock"),
                },
                Channel {
                    direction: Direction::ToHost,
                    port: PROXY_PORT,
                    // Only the user can open the folder, so nothing but this VM uses the proxy.
                    socket: folder.join("net.sock"),
                },
            ],
            shares: shares(setup.plan),
            clock_port: Some(CLOCK_PORT),
            nested: setup.nested,
            translator: setup.translator,
        };
        let connection = Connection {
            ssh: setup.tools.ssh.clone(),
            connect: setup.tools.connect.clone(),
            socket: folder.join("ssh.sock"),
            greeting: setup.backend.greeting(SSH_PORT),
            user: USER.into(),
        };
        let root = Connection {
            user: "root".into(),
            ..connection.clone()
        };
        let launch = setup.backend.command(&machine)?;
        Ok(Self {
            run,
            launch,
            connection,
            root,
        })
    }

    /// Creates the disks, starts the VM and prepares it for programs.
    fn start<'a>(
        self,
        setup: &Setup,
        extra: Option<&Extra>,
        signals: &'a Signals,
        deadline: &mut Instant,
    ) -> Result<Vm<'a>, End> {
        let folder = self.run.path().to_owned();
        let disk = folder.join("root.img");
        if let Some(prepared) = &setup.prepared {
            clone_prepared(prepared, &disk)?;
        } else {
            setup.template().clone_to(
                &disk,
                &Progress {
                    preparing: &|| notice("preparing the disk for new VMs, once per version"),
                    stopped: &|| signals.stop().is_some(),
                },
            )?;
        }
        if let Some(extra) = extra {
            (extra.create)(&folder.join(extra.file))?;
        }
        hotdesk_proxy::start(&folder.join("net.sock"))
            .context("cannot provide a network for the VM")?;
        *deadline = Instant::now() + START_TIMEOUT;
        let mut run = self.run;
        let mut vm = Vm {
            console: Console::new(run.start_vm(&self.launch.command)?),
            run,
            signals,
            _open: self.launch.open,
        };
        vm.wait_until_ready(*deadline)?;
        vm.set_up(setup.plan, &self.root, *deadline)?;
        Ok(vm)
    }
}

/// Fails with [`DiskGone`] if somebody has deleted it.
fn clone_prepared(original: &Path, disk: &Path) -> Result<()> {
    hotdesk_disk::clone(original, disk).map_err(|error| {
        if original.exists() {
            error
        } else {
            DiskGone.into()
        }
    })
}

fn run_in_vm(
    setup: &Setup,
    signals: &Signals,
    terminal: &Terminal,
    state: &mut State,
) -> Result<End> {
    let caches = setup
        .caches
        .as_ref()
        .filter(|_| !setup.plan.caches.is_empty());
    ensure!(
        caches.is_some() || setup.plan.caches.is_empty(),
        "there is no disk for the caches"
    );
    let extra = caches.map(|caches| Extra {
        file: "caches.img",
        serial: Some(hotdesk_setup::CACHE_DISK),
        create: caches.open,
    });
    let prestart = Prestart::new(setup, extra.as_ref(), signals)?;
    let program = Program {
        command: setup.command.clone(),
        folder: Some(setup.current.clone()),
        environment: setup.plan.variables.clone(),
        terminal: terminal.is_interactive(),
    };
    let login = prestart.run.path().join("connected");
    let connection = prestart.connection.clone();
    let root = prestart.root.clone();
    // This can fail because of what the user has asked for. Find out before the slow part.
    let mut ssh_command = connection.command(&program, &login)?;

    let mut deadline = Instant::now();
    let mut vm = match prestart.start(setup, extra.as_ref(), signals, &mut deadline) {
        Ok(vm) => vm,
        Err(end) => return Ok(end),
    };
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
    if !state.connected {
        return Ok(end);
    }
    let mut patience = Patience::new(signals);
    let flushed = match end {
        End::Program(_) | End::Stopped => vm.flush(setup.plan, &root, &mut patience),
        End::VmLost(_) => Err(anyhow!("the VM was lost")),
    };
    state.unsaved = flushed.is_err();
    if let Some(question) = &setup.question
        // Otherwise, the VM does not answer.
        && !state.unsaved
    {
        state.answer = vm.answer(question.script, &root, &mut patience).ok();
    }
    // This stops everything in the VM, so it comes last.
    if let (Some(caches), Some(extra)) = (caches, extra) {
        // It can take long enough for messages.
        let ended_by_itself = matches!(end, End::Program(_)) && signals.stop().is_none();
        state.leave(terminal, ended_by_itself);
        let disk = vm.run.path().join(extra.file);
        state.lost_caches = flushed
            .and_then(|()| vm.save_caches(&root, &disk, &mut patience, caches.keep))
            .err();
    }
    Ok(end)
}

fn prepare_in_vm(setup: &Setup, preparation: &Preparation, signals: &Signals) -> Result<End> {
    ensure!(
        setup.plan.caches.is_empty(),
        "a VM that prepares its disk must not see caches"
    );
    let clone_other;
    let extra = match &preparation.other_disk {
        Some(original) => {
            clone_other = |target: &Path| clone_prepared(original, target);
            Some(Extra {
                file: "other.img",
                serial: None,
                create: &clone_other,
            })
        }
        None => None,
    };
    let prestart = Prestart::new(setup, extra.as_ref(), signals)?;
    let mut environment = setup.plan.variables.clone();
    if let Ok(size) = tcgetwinsize(stderr()) {
        environment.push(("COLUMNS".to_owned(), size.ws_col.to_string().into()));
    }
    let program = Program {
        command: setup.command.clone(),
        folder: None,
        environment,
        // Programs show their progress differently then.
        terminal: stderr().is_terminal(),
    };
    let login = prestart.run.path().join("connected");
    let connection = prestart.connection.clone();
    let root = prestart.root.clone();
    let disk = prestart.run.path().join("root.img");
    let mut ssh_command = connection.command(&program, &login)?;
    ssh_command
        .stdin(Stdio::null())
        .stdout(stderr().as_fd().try_clone_to_owned()?);

    let mut deadline = Instant::now();
    let mut vm = match prestart.start(setup, extra.as_ref(), signals, &mut deadline) {
        Ok(vm) => vm,
        Err(end) => return Ok(end),
    };
    let mut client = Client(
        ssh_command
            .spawn()
            .with_context(|| format!("cannot run {}", setup.tools.ssh.display()))?,
    );
    let end = vm.wait_for_program(&mut client, &connection, &login, deadline);
    drop(client);
    match end {
        Ok(End::Program(0)) => {}
        Ok(end) | Err(end) => return Ok(end),
    }
    let result = match vm
        .ask(&root, &format!("cat {}", preparation.result))
        .and_then(|result| vm.shut_down(&root, preparation.finish).map(|()| result))
    {
        Ok(result) => result,
        Err(end) => return Ok(end),
    };
    let check = || match signals.stop() {
        Some(_) => Err(End::Stopped),
        None => Ok(()),
    };
    if let Err(end) = store_disk(&disk, signals, check) {
        return Ok(end);
    }
    ensure!(
        hotdesk_disk::is_clean(&disk)?,
        "the VM has left its disk in a bad state"
    );
    (preparation.keep)(&disk, &result)?;
    Ok(End::Program(0))
}

fn shares(plan: &Plan) -> Vec<Share> {
    let share = |(position, mount): (usize, &Mount)| Share {
        tag: hotdesk_setup::tag(position),
        folder: mount.source.clone(),
        read_only: mount.access != Access::Writable,
    };
    plan.mounts.iter().enumerate().map(share).collect()
}

fn read_cmdline(image: &Path) -> Result<String> {
    let path = image.join("cmdline");
    let text =
        fs::read_to_string(&path).with_context(|| format!("cannot read {}", path.display()))?;
    Ok(text.trim().to_owned())
}

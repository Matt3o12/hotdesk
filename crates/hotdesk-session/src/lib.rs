//! One session: start a VM, connect the terminal to a program in it, delete the VM. Or a VM that only
//! prepares a disk for later sessions.

mod console;
mod door;
mod editor;
mod ending;
mod files;
mod input;
mod ports;
mod signals;
mod storing;
mod vm;

#[cfg(test)]
mod integration;

use std::{
    cell::RefCell,
    ffi::{OsStr, OsString},
    fmt,
    fs::{self, File},
    io::{IsTerminal, stderr},
    os::fd::AsFd,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::Arc,
    thread::sleep,
    time::{Duration, Instant},
};

use anyhow::{Context, Error, Result, anyhow, ensure};
use hotdesk_control::Answer;
use hotdesk_disk::{Progress, Template};
use hotdesk_input::{Input, Requests, Shortcut};
use hotdesk_notice::notice;
use hotdesk_ports::Tunnels;
use hotdesk_rules::{Access, Kept, Mount, Plan, USER, key_title};
use hotdesk_run::{Run, State as RunState, find, remove_dead};
use hotdesk_running::{Newcomer, PREPARING, Session, new_id};
use hotdesk_ssh::{Client, Connection, Program};
use hotdesk_terminal::Terminal;
use hotdesk_vm::{Backend, Channel, Direction, Disk, Group, Launch, Machine, Share, check_devices};
use rustix::termios::tcgetwinsize;
use tracing::{debug, info, trace, warn};

use crate::door::Door;
use crate::ending::Step;
use crate::files::{CLIENTS_PER_PROGRAM, Files};
use crate::ports::Way;
use crate::{
    console::Console,
    storing::{Left, Storing, store},
    vm::{CacheDisk, End, Vm, store_disk},
};
pub use hotdesk_control::Editor;
pub use hotdesk_proxy::Reach;

pub use crate::{
    door::Entrance,
    editor::{Desk, Editing, Lost},
    files::raise_limit,
    input::watch,
    ports::{Contact, owner, ports, url, usage},
    signals::Signals,
    vm::LOST_TIMEOUT,
};

// What the image promises, see nix/vm-image/default.nix.
const SSH_PORT: u32 = 22;
const CLOCK_PORT: u32 = 1024;
const PROXY_PORT: u32 = 1080;
const PORTS_PORT: u32 = 1081;
const TUNNELS_PORT: u32 = 1082;

/// Asks the VM for connections to ports of its programs. Not longer than the names of the other sockets.
const PORTS_SOCKET: &str = "fwd.sock";

/// Runs programs in the VM.
const SSH_SOCKET: &str = "ssh.sock";

/// The same for programs that the user starts later. Whatever happens to those does not affect the VM.
const LATER_SOCKET: &str = "sub.sock";

/// The same for the main program, whose ssh is suspended during a dialog, or waits for a terminal that takes nothing.
const MAIN_SOCKET: &str = "run.sock";

/// Where the main program opens files in the user's editor
const EDITOR_SOCKET: &str = "ed.sock";

/// Where the VM opens them
const TUNNELS_SOCKET: &str = "tun.sock";
/// With less, the system in the VM does not start reliably.
const MIN_MEMORY_MIB: u64 = 128;

/// From the start of the VM's process until the login has succeeded. Usually this takes less than a second, also on a busy
/// computer, so something is wrong if it does not. Whatever can take longer has to happen before or after that.
const START_TIMEOUT: Duration = Duration::from_secs(20);

/// The VM's disk with its system, in the folder of the image and in that of each run
const DISK: &str = "root.img";

/// Size of the VM's disk. More than the host has is fine, because it only uses space for what
/// is written.
const DISK_SIZE: u64 = 64 << 30;

/// What every VM needs, whatever it is for.
#[derive(Clone)]
pub struct Setup<'a> {
    pub backend: &'a dyn Backend,
    pub tools: Tools,
    /// Folder for everything that hotdesk stores.
    pub cache: PathBuf,
    pub kernel: PathBuf,
    /// Folder with the system disk and the kernel command line that belongs to it.
    pub image: PathBuf,
    /// The disk of a newer version of the system in the image. The VM gets a clone of it. Without one, it gets the system
    /// of the image.
    pub system: Option<PathBuf>,
    /// Where the VM can connect to
    pub reach: Reach,
    pub cpus: u32,
    pub memory_mib: u64,
}

/// What only the VM of a session gets, in which the user works.
pub struct UserSession<'a> {
    /// How the session introduces itself to others
    pub newcomer: Newcomer,
    /// What to run in the VM.
    pub command: Vec<OsString>,
    /// Where to run it, a path in the VM.
    pub current: PathBuf,
    /// What the VM receives from the host.
    pub plan: &'a Plan,
    /// Those of [`Plan::variables`] that other programs get, which the user starts later in the same VM.
    pub shared_variables: Vec<(String, OsString)>,
    pub programs: Vec<Programs>,
    /// Whether the VM can run VMs of its own.
    pub nested: bool,
    /// How the VM recognises the platform's translator for programs of `x86_64`, if it gets that.
    pub translator: Option<&'static str>,
    /// The ports of the VM that are available on the host from the start, each of them once.
    pub ports: Vec<u16>,
    /// Without it, only text can be pasted.
    pub paste: Option<Paste>,
    /// Opens files of the VM on the host. Without it, nothing of that runs.
    pub editor: Option<Editing>,
    /// The disks for what the plan keeps
    pub caches: Caches<'a>,
    /// Something to find out at the end.
    pub question: Option<Question<'a>>,
}

/// Lets the user paste images and files.
#[derive(Debug, Clone)]
pub struct Paste {
    /// The program that reads the clipboard
    pub clipboard: PathBuf,
    /// The files in these folders need no question. Free of links
    pub allowed: Vec<PathBuf>,
    /// How long a dialog is there before keys count
    pub delay: Duration,
}

/// A disk with programs that something in the plan looks for in the VM. The VM gets a clone of it, so it can neither change
/// the original nor be disturbed if that is deleted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Programs {
    /// How the VM recognises it, with at most 20 characters
    pub serial: &'static str,
    /// The original on the host
    pub disk: PathBuf,
}

/// Where the disks come from and go to that later sessions get again. There is one for each [`Kept`] of the plan.
#[derive(Clone)]
pub struct Caches<'a> {
    /// Creates this disk at this path.
    pub open: &'a dyn Fn(Kept, &Path) -> Result<()>,
    /// Receives this disk at the end and moves it, if the session has changed something on it. The VM is
    /// gone by then, and the disk is complete and stored for certain. It is deleted if it is not moved.
    pub keep: &'a dyn Fn(Kept, &Path) -> Result<()>,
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

/// What only a VM gets that prepares a disk for later sessions.
pub struct Preparation<'a> {
    /// What to run in the VM.
    pub command: Vec<OsString>,
    /// What the VM receives from the host. It must not keep anything.
    pub plan: &'a Plan,
    pub programs: Vec<Programs>,
    /// How the VM recognises the new disk, as in [`Programs::serial`]
    pub serial: &'static str,
    /// Creates it at this path.
    pub create: &'a dyn Fn(&Path) -> Result<()>,
    /// The program leaves this file in the VM if it succeeds.
    pub result: &'a str,
    /// Receives what the program writes to standard output, instead of the user.
    pub log: Option<&'a File>,
    /// A script for the VM's root, after the program has succeeded. It has to unmount the disk.
    pub finish: &'a str,
    /// Receives the disk once the VM is gone, and the content of the file. The disk is deleted if it is not moved.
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
    /// What the VM says to the question at the end
    answer: Option<Vec<u8>>,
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
    #[must_use]
    pub fn with_system(self, system: Option<PathBuf>) -> Self {
        Self { system, ..self }
    }

    /// Creates a disk with the system of the image.
    pub fn clone_image(&self, target: &Path, signals: &Signals) -> Result<()> {
        self.template().clone_to(
            target,
            &Progress {
                preparing: &|| notice("preparing the disk for new VMs, once per version"),
                waiting: &|| {
                    notice("waiting for another hotdesk, which prepares the disk for new VMs");
                },
                stopped: &|| signals.stop().is_some(),
            },
        )
    }

    /// How the disk for new VMs is made. It is only made when it is needed.
    fn template(&self) -> Template<'_> {
        template(&self.cache, &self.image, &self.tools.resize2fs)
    }
}

/// How the disk for new VMs is made from an image, in the folder for what can be created again
pub fn template<'a>(cache: &Path, image: &Path, resize2fs: &'a Path) -> Template<'a> {
    Template {
        folder: cache.join("templates"),
        image: image.join(DISK),
        size: DISK_SIZE,
        resize2fs,
    }
}

/// A disk that a session names was deleted before the VM could start. Nothing has happened yet, so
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
pub fn run(setup: &Setup, session: &UserSession, signals: &Signals) -> Result<Outcome> {
    let terminal = Terminal::save();
    let mut state = State::default();
    let result = run_in_vm(setup, session, signals, &terminal, &mut state);
    let is_disk_gone = matches!(&result, Ok(End::Failed(error)) if error.is::<DiskGone>());
    let ended_by_itself = matches!(result, Ok(End::Program(_))) && signals.stop().is_none();
    state.leave(&terminal, ended_by_itself);
    // Then there is another start.
    let is_repeated = is_disk_gone && signals.stop().is_none();
    if !is_repeated {
        log_end(&result, signals);
        signals.begin_step(Step::CLEANING_UP);
    }
    if let (Some(question), Some(answer)) = (&session.question, state.answer) {
        (question.answer)(&answer);
    }
    outcome(result, signals)
}

/// What the user calls the content of these disks.
fn title(kept: &[Kept]) -> String {
    let mut titles: Vec<_> = kept
        .iter()
        .map(|kept| match kept {
            Kept::Caches(_) => "the caches",
            Kept::ServiceData(data) => data.title,
        })
        .collect();
    titles.dedup();
    titles.join(" and ")
}

/// What is lost, and why. Says it only once if that is the same for all disks of the session.
fn summarize<'a>(lost: &'a [(usize, String)], kept: &[Kept]) -> Vec<(String, &'a str)> {
    if let [(_, reason), others @ ..] = lost
        && lost.len() == kept.len()
        && others.iter().all(|(_, other)| other == reason)
    {
        return vec![(format!("{} of this session", title(kept)), reason)];
    }
    let keys = kept.iter().filter(|kept| matches!(kept, Kept::Caches(_)));
    let has_keys = keys.count() > 1;
    lost.iter()
        .filter_map(|(position, reason)| {
            let kept = *kept.get(*position)?;
            let what = title(&[kept]);
            let what = match kept {
                Kept::Caches(key) if has_keys => {
                    format!("{what} of this session {}", key_title(key))
                }
                _ => format!("{what} of this session"),
            };
            Some((what, reason.as_str()))
        })
        .collect()
}

/// Runs a program that writes to a new disk, which is kept if this succeeds. What the program
/// writes goes to standard error, and it gets no input.
pub fn prepare(setup: &Setup, preparation: &Preparation, signals: &Signals) -> Result<Outcome> {
    let terminal = Terminal::save();
    let result = prepare_in_vm(setup, preparation, signals);
    terminal.restore();
    outcome(result, signals)
}

/// Starts a VM with this plan only to find out whether it works. The script for its root has to succeed.
pub fn try_out(setup: &Setup, plan: &Plan, script: &str, signals: &Signals) -> Result<Outcome> {
    let result = try_out_in_vm(setup, plan, script, signals);
    outcome(result, signals)
}

/// Errors that the VM has caused are already in the log.
fn log_end(result: &Result<End>, signals: &Signals) {
    match (result, signals.stop()) {
        (_, Some(signal)) => info!("the session has ended after signal {signal}"),
        (Ok(End::Program(status)), None) => info!("the session has ended with status {status}"),
        (Ok(End::VmLost(_) | End::Stopped), None) => warn!("the session has ended early"),
        (Ok(End::Failed(error)) | Err(error), None) => {
            warn!("the session has failed: {error:#}");
        }
    }
}

fn outcome(result: Result<End>, signals: &Signals) -> Result<Outcome> {
    if let Some(signal) = signals.stop() {
        // Errors are only a consequence.
        return Ok(Outcome::Stopped(signal));
    }
    match result? {
        End::Program(status) => Ok(Outcome::Exited(status)),
        End::VmLost(error) | End::Failed(error) => Err(error),
        End::Stopped => Err(anyhow!("interrupted")),
    }
}

fn runs(cache: &Path) -> PathBuf {
    cache.join("runs")
}

/// Ends the VMs of sessions that have crashed. Without this, they could still write to a folder of the host. Fails if one
/// of them may still run.
pub fn end_dead(cache: &Path) -> Result<()> {
    hotdesk_run::end_dead(&runs(cache), &|| false)
}

/// All sessions that run now, the oldest one first
#[derive(Debug)]
pub struct Running {
    pub sessions: Vec<Contact>,
    /// Folders of runs that cannot be read. There could be more sessions.
    pub errors: Vec<Error>,
}

/// `cache` is the folder for everything that hotdesk stores. No other hotdesk has to wait for this.
pub fn running(cache: &Path) -> Running {
    let seen = find(&runs(cache));
    let alive = seen.runs.into_iter();
    let alive = alive.filter(|run| run.state == RunState::Alive);
    let contact = |run: hotdesk_run::Found| {
        Some(Contact {
            session: Session::read(&run.description?)?,
            folder: run.folder,
        })
    };
    let mut sessions: Vec<_> = alive.filter_map(contact).collect();
    sessions.sort_by(|a, b| a.session.order().cmp(&b.session.order()));
    trace!("{} sessions run with {}", sessions.len(), cache.display());
    Running {
        sessions,
        errors: seen.errors,
    }
}

/// What the user may not expect of a session. It is missing if nobody knows which one it is.
#[derive(Debug, PartialEq, Eq)]
pub enum Oddity {
    /// Its hotdesk is gone, but its VM still runs. The next start ends it.
    OnlyVm(Option<Session>),
    /// Its hotdesk is gone, but the system cannot end the process of its VM, which has this ID. Its files stay as long,
    /// in this folder.
    Stuck(Option<Session>, u32, PathBuf),
    /// Its hotdesk and its VM are gone, but the system has not let go of the disks in this folder.
    InUse(Option<Session>, PathBuf),
    /// Its hotdesk is gone, and only files are left. The next start deletes them.
    OnlyFiles(Option<Session>),
    /// It runs, but [`running`] does not contain it.
    Unknown,
    /// A folder that may belong to a session cannot be read, for this reason.
    Unreadable(String),
}

/// Creating or deleting a run takes less than this.
const RUN_CHANGE: Duration = Duration::from_millis(200);

/// Changes nothing, and no other hotdesk has to wait for it.
pub fn oddities(cache: &Path) -> Vec<Oddity> {
    lasting_oddities(cache, || sleep(RUN_CHANGE))
}

fn lasting_oddities(cache: &Path, wait: impl FnOnce()) -> Vec<Oddity> {
    let mut found = look_for_oddities(cache);
    if !found.is_empty() {
        // Whatever is just being created or deleted looks odd for a moment.
        wait();
        let still = look_for_oddities(cache);
        found.retain(|oddity| still.contains(oddity));
    }
    found.into_iter().map(|(_, oddity)| oddity).collect()
}

/// Each with the folder of its run, if that can be read
fn look_for_oddities(cache: &Path) -> Vec<(Option<PathBuf>, Oddity)> {
    let seen = find(&runs(cache));
    let errors = seen.errors.into_iter();
    let unreadable = errors.map(|error| (None, Oddity::Unreadable(format!("{error:#}"))));
    let odd = seen.runs.into_iter().filter_map(|run| {
        let description = run.description.as_deref();
        let session = description.and_then(Session::read);
        let oddity = match run.state {
            RunState::OnlyVm => Oddity::OnlyVm(session),
            RunState::Stuck(pid) => Oddity::Stuck(session, pid, run.folder.clone()),
            RunState::InUse => Oddity::InUse(session, run.folder.clone()),
            RunState::Dead => Oddity::OnlyFiles(session),
            RunState::Alive if session.is_some() || description == Some(PREPARING) => return None,
            RunState::Alive => Oddity::Unknown,
        };
        Some((Some(run.folder), oddity))
    });
    odd.chain(unreadable).collect()
}

type Create<'a> = Box<dyn Fn(&Path) -> Result<()> + 'a>;

/// A disk besides that of the system.
struct Extra<'a> {
    /// The name of its file
    file: String,
    serial: Option<String>,
    create: Create<'a>,
}

/// Fails if this is too little for any VM. The computer can also have less than a VM should get, which its backend finds
/// out.
pub fn check_memory(mib: u64) -> Result<()> {
    ensure!(
        mib >= MIN_MEMORY_MIB,
        "the VM needs at least {MIN_MEMORY_MIB}MB of memory"
    );
    Ok(())
}

/// A VM that is about to start, with everything that can fail before that.
struct Prestart<'a> {
    setup: &'a Setup<'a>,
    plan: &'a Plan,
    extra: Vec<Extra<'a>>,
    /// Missing for a VM in which no user works
    session: Option<&'a UserSession<'a>>,
    /// Of the session
    id: String,
    /// Empty if this only prepares something
    name: String,
    run: Run,
    launch: Launch,
    connection: Connection,
    root: Connection,
    door: Arc<Door>,
}

impl<'a> Prestart<'a> {
    fn new(
        setup: &'a Setup,
        plan: &'a Plan,
        extra: Vec<Extra<'a>>,
        session: Option<&'a UserSession>,
        signals: &Signals,
    ) -> Result<Self> {
        check_memory(setup.memory_mib)?;
        check_devices(plan.devices(), extra.len())?;
        let stopped = || signals.stop().is_some();
        let runs = runs(&setup.cache);
        if let Err(error) = remove_dead(&runs, &stopped)
            && !stopped()
        {
            // This does not affect a new VM.
            notice(format!("{error:#}"));
        }
        let id = new_id().context("cannot choose an ID for the session")?;
        let describe = |others: &[Vec<u8>]| match session {
            Some(session) => session.newcomer.describe(&id, setup.memory_mib, others),
            None => Ok(PREPARING.to_vec()),
        };
        let name = RefCell::default();
        let describe = |others: &[Vec<u8>]| {
            let description = describe(others)?;
            let session = Session::read(&description);
            name.replace(session.map_or_default(|session| session.name));
            Ok(description)
        };
        let run = Run::create(&runs, &stopped, &describe)?;
        let folder = run.path();

        let mut disks = vec![Disk {
            path: folder.join(DISK),
            serial: None,
        }];
        disks.extend(extra.iter().map(|extra| Disk {
            path: folder.join(&extra.file),
            serial: extra.serial.clone(),
        }));
        let machine = Machine {
            owner: run.lock(),
            kernel: setup.kernel.clone(),
            cmdline: read_cmdline(&setup.image)?,
            cpus: setup.cpus,
            memory_mib: setup.memory_mib,
            disks,
            channels: vec![
                Channel {
                    direction: Direction::ToVm,
                    port: SSH_PORT,
                    socket: folder.join(SSH_SOCKET),
                },
                Channel {
                    direction: Direction::ToVm,
                    port: PORTS_PORT,
                    socket: folder.join(PORTS_SOCKET),
                },
                Channel {
                    direction: Direction::ToHost,
                    port: TUNNELS_PORT,
                    socket: folder.join(TUNNELS_SOCKET),
                },
                Channel {
                    direction: Direction::ToHost,
                    port: PROXY_PORT,
                    // Only the user can open the folder, so nothing but this VM uses the proxy.
                    socket: folder.join("net.sock"),
                },
            ],
            shares: shares(plan),
            group: group(plan),
            clock_port: Some(CLOCK_PORT),
            nested: session.is_some_and(|session| session.nested),
            translator: session.and_then(|session| session.translator),
        };
        let connection = Connection {
            ssh: setup.tools.ssh.clone(),
            connect: setup.tools.connect.clone(),
            socket: folder.join(SSH_SOCKET),
            greeting: setup.backend.greeting(SSH_PORT),
            user: USER.into(),
        };
        let root = Connection {
            user: "root".into(),
            ..connection.clone()
        };
        let launch = setup.backend.command(&machine)?;
        Ok(Self {
            setup,
            plan,
            extra,
            session,
            id,
            name: name.into_inner(),
            run,
            launch,
            connection,
            root,
            door: Arc::default(),
        })
    }

    /// Creates the disks, starts the VM and prepares it for programs.
    fn start<'b>(self, signals: &'b Signals, deadline: &mut Instant) -> Result<Vm<'b>, End> {
        let setup = self.setup;
        let start = Instant::now();
        let folder = self.run.path().to_owned();
        let disk = folder.join(DISK);
        match &setup.system {
            Some(system) => clone_prepared(system, &disk)?,
            None => setup.clone_image(&disk, signals)?,
        }
        for extra in &self.extra {
            (extra.create)(&folder.join(&extra.file))?;
        }
        let files = Files::new();
        hotdesk_proxy::start(&folder.join("net.sock"), files.proxy, setup.reach.clone())
            .context("cannot provide a network for the VM")?;
        let tunnels = Tunnels::listen(&folder.join(TUNNELS_SOCKET), files.ports)?;
        let ports = match self.session {
            Some(session) => {
                let way = Way {
                    socket: folder.join(PORTS_SOCKET),
                    greeting: setup.backend.greeting(PORTS_PORT),
                };
                let ports = ports::start(
                    &folder,
                    self.id,
                    &self.name,
                    tunnels,
                    way,
                    &session.ports,
                    self.door,
                );
                Some(ports?)
            }
            None => None,
        };
        debug!("the disks are ready after {:.1?}", start.elapsed());
        info!(
            "starting a VM with {} CPUs and {} MB of memory",
            setup.cpus, setup.memory_mib
        );
        let start = Instant::now();
        // Everything before this can take as long as it needs.
        *deadline = Instant::now() + START_TIMEOUT;
        let mut run = self.run;
        let console = Console::new(run.start_vm(&self.launch.command)?);
        let mut vm = Vm {
            console,
            run,
            signals,
            _ports: ports,
            _open: self.launch.open,
        };
        vm.wait_until_ready(*deadline)?;
        debug!("the VM has booted after {:.1?}", start.elapsed());
        vm.set_up(self.plan, &self.root, *deadline)?;
        info!("the VM is ready after {:.1?}", start.elapsed());
        Ok(vm)
    }
}

/// Fails with [`DiskGone`] if somebody has deleted it.
fn clone_prepared(original: &Path, disk: &Path) -> Result<()> {
    hotdesk_disk::clone(original, disk).map_err(|error| {
        if original.exists() {
            error
        } else {
            info!("a disk was deleted while the VM was starting");
            DiskGone.into()
        }
    })
}

/// The disks for a session besides that of the system. Those for `kept` come first, in the same order.
fn extra_disks<'a>(
    kept: &[Kept<'a>],
    caches: &'a Caches,
    programs: &'a [Programs],
) -> Vec<Extra<'a>> {
    let kept = kept.iter().enumerate().map(|(position, &kept)| Extra {
        file: format!("caches-{position}.img"),
        serial: Some(hotdesk_setup::cache_disk(position)),
        create: Box::new(move |disk| (caches.open)(kept, disk)),
    });
    kept.chain(program_disks(programs)).collect()
}

fn program_disks(programs: &[Programs]) -> impl Iterator<Item = Extra<'_>> {
    let programs = programs.iter().enumerate();
    programs.map(|(position, Programs { serial, disk })| Extra {
        file: format!("programs-{position}.img"),
        serial: Some((*serial).to_owned()),
        create: Box::new(move |target| clone_prepared(disk, target)),
    })
}

/// The connection for the main program, which does not hold up any other. It needs [`relay`].
fn relayed(connection: &Connection, run: &Path) -> Connection {
    Connection {
        socket: run.join(MAIN_SOCKET),
        greeting: None,
        ..connection.clone()
    }
}

fn relay(relayed: &Connection, connection: &Connection) -> Result<()> {
    let (socket, greeting) = (connection.socket.clone(), connection.greeting.clone());
    hotdesk_relay::listen(&relayed.socket, socket, greeting, 1)?;
    Ok(())
}

fn run_in_vm(
    setup: &Setup,
    session: &UserSession,
    signals: &Signals,
    terminal: &Terminal,
    state: &mut State,
) -> Result<End> {
    let kept = session.plan.kept();
    let extra = extra_disks(&kept, &session.caches, &session.programs);
    let prestart = Prestart::new(setup, session.plan, extra, Some(session), signals)?;
    let cache_disks: Vec<_> = prestart
        .extra
        .iter()
        .take(kept.len())
        .map(|extra| CacheDisk {
            path: prestart.run.path().join(&extra.file),
        })
        .collect();
    let mut program = Program {
        id: String::new(),
        command: session.command.clone(),
        folder: Some(session.current.clone()),
        environment: session.plan.variables.clone(),
        terminal: terminal.is_interactive(),
    };
    let editor = session.editor.clone().filter(|_| program.terminal);
    let editor =
        editor.and_then(|editor| editor.listen(prestart.run.path(), EDITOR_SOCKET.to_owned()));
    let (mut desk, requests) = editor.unzip();
    program
        .environment
        .extend(desk.as_ref().map(Desk::variable));
    let login = prestart.run.path().join("connected");
    let connection = prestart.connection.clone();
    let root = prestart.root.clone();
    let door = Arc::clone(&prestart.door);
    let relayed = relayed(&connection, prestart.run.path());
    // This can fail because of what the user has asked for. Find out before the slow part.
    let ssh_command = relayed.command(&program, Some(&login))?;

    let mut deadline = Instant::now();
    let mut vm = match prestart.start(signals, &mut deadline) {
        Ok(vm) => vm,
        Err(end) => return Ok(end),
    };
    relay(&relayed, &connection)?;
    let_others_in(setup, session, vm.run.path(), &door)?;
    let pasted = vm.run.path().join("pasted");
    let paste = session.paste.as_ref().filter(|_| program.terminal);
    let paste = paste.map(|paste| input::paste(paste, session.plan, pasted, &connection));
    let (mut client, mut input) = start_program(ssh_command, paste, requests)?;
    if let Some(desk) = &mut desk {
        desk.connect(&connection);
    }
    let end = vm
        .wait_for_program(&mut client, (&connection, &program), &login, deadline)
        .unwrap_or_else(|end| end);
    info!("the program is over");
    let start = Instant::now();
    // Other programs in the VM end before it stores everything.
    door.close();
    state.connected = login.exists();
    let mut storing =
        Storing::new("saving everything takes a moment. Ctrl-C shows what is lost by quitting");
    signals.set_vm(vm.run.vm_process()?);
    let title = (!kept.is_empty()).then(|| title(&kept));
    signals.begin_step(if state.connected {
        Step::storing(title.as_deref(), &session.plan.finishes)
    } else {
        Step::CLEANING_UP
    });
    // A dialog stops the connection, which could then not end by itself and would have to be killed.
    if let Some(input) = &mut input {
        input.stop();
    }
    let lost = desk.map(Desk::finish);
    // The program can write until its connection ends.
    drop(client);
    // From now on, the terminal belongs to hotdesk again.
    drop(input);
    if !state.connected {
        return Ok(end);
    }
    // From now on, there can be messages, and Ctrl-C belongs to hotdesk.
    let ended_by_itself = matches!(end, End::Program(_)) && signals.stop().is_none();
    state.leave(terminal, ended_by_itself);
    lost.iter().for_each(Lost::tell);
    let left = Left {
        plan: session.plan,
        question: session.question.as_ref(),
        caches: &session.caches,
        disks: &cache_disks,
        is_lost: matches!(end, End::VmLost(_) | End::Failed(_)),
        tell: &|loss, message| {
            warn!("{loss}");
            notice(message);
        },
    };
    state.answer = store(&left, &mut vm, &root, &mut storing);
    info!("storing everything took {:.1?}", start.elapsed());
    Ok(end)
}

/// From now on, the user can run other programs in the VM.
fn let_others_in(setup: &Setup, session: &UserSession, folder: &Path, door: &Door) -> Result<()> {
    let max = Files::new().programs;
    let clients = hotdesk_relay::listen(
        &folder.join(LATER_SOCKET),
        folder.join(SSH_SOCKET),
        setup.backend.greeting(SSH_PORT),
        CLIENTS_PER_PROGRAM * max,
    )?;
    let editor = session.editor.as_ref().map(|editor| Editor {
        command: editor.command.clone(),
        delay: editor.delay,
    });
    let answer = Answer::Entered {
        project: session.newcomer.project.clone().into(),
        variables: session.shared_variables.clone(),
        editor,
    };
    door.open(answer, clients, max)
}

/// Connects the user's terminal to the program.
fn start_program(
    mut ssh: Command,
    paste: Option<Shortcut>,
    requests: Option<Requests>,
) -> Result<(Client, Option<Input>)> {
    let input = input::watch(paste, requests, &mut ssh);
    let client = Client::start(&mut ssh)?;
    if let Some(input) = &input {
        input.start(client.0.id());
    }
    Ok((client, input))
}

fn prepare_in_vm(setup: &Setup, preparation: &Preparation, signals: &Signals) -> Result<End> {
    ensure!(
        preparation.plan.kept().is_empty(),
        "a VM that prepares a disk must not see caches"
    );
    let mut extra: Vec<_> = program_disks(&preparation.programs).collect();
    extra.push(Extra {
        file: "new.img".to_owned(),
        serial: Some(preparation.serial.to_owned()),
        create: Box::new(preparation.create),
    });
    let prestart = Prestart::new(setup, preparation.plan, extra, None, signals)?;
    let mut environment = preparation.plan.variables.clone();
    if let Ok(size) = tcgetwinsize(stderr()) {
        environment.push(("COLUMNS".to_owned(), size.ws_col.to_string().into()));
    }
    let program = Program {
        id: String::new(),
        command: preparation.command.clone(),
        folder: None,
        environment,
        // Programs show their progress differently then.
        terminal: preparation.log.is_none() && stderr().is_terminal(),
    };
    let login = prestart.run.path().join("connected");
    let connection = prestart.connection.clone();
    let root = prestart.root.clone();
    let disk = prestart.run.path().join("new.img");
    let relayed = relayed(&connection, prestart.run.path());
    let mut ssh_command = relayed.command(&program, Some(&login))?;
    let output = match preparation.log {
        Some(log) => log.try_clone()?.into(),
        None => stderr().as_fd().try_clone_to_owned()?,
    };
    ssh_command.stdin(Stdio::null()).stdout(output);

    let mut deadline = Instant::now();
    let mut vm = match prestart.start(signals, &mut deadline) {
        Ok(vm) => vm,
        Err(end) => return Ok(end),
    };
    relay(&relayed, &connection)?;
    let mut client = Client::start(&mut ssh_command)?;
    let end = vm.wait_for_program(&mut client, (&connection, &program), &login, deadline);
    drop(client);
    match end {
        Ok(End::Program(0)) => {}
        Ok(end) | Err(end) => return Ok(end),
    }
    let mut storing = Storing::new("storing what was prepared takes a moment");
    let result = match vm
        .ask(&root, &format!("cat {}", preparation.result), &mut storing)
        .and_then(|result| {
            vm.ask(&root, preparation.finish, &mut storing)?;
            vm.stop(&mut storing)?;
            Ok(result)
        }) {
        Ok(result) => result,
        Err(end) => return Ok(end),
    };
    let check = || {
        storing.check();
        match signals.stop() {
            Some(_) => Err(End::Stopped),
            None => Ok(()),
        }
    };
    if let Err(end) = store_disk(&disk, signals, check) {
        return Ok(end);
    }
    ensure!(
        hotdesk_disk::is_clean(&disk)?,
        "the VM has left the new disk in a bad state"
    );
    (preparation.keep)(&disk, &result)?;
    Ok(End::Program(0))
}

fn try_out_in_vm(setup: &Setup, plan: &Plan, script: &str, signals: &Signals) -> Result<End> {
    let prestart = Prestart::new(setup, plan, Vec::new(), None, signals)?;
    let root = prestart.root.clone();
    let mut deadline = Instant::now();
    let answer = prestart.start(signals, &mut deadline).and_then(|mut vm| {
        let mut storing = Storing::new("checking the new system takes a moment");
        vm.ask(&root, script, &mut storing)
    });
    Ok(answer.map_or_else(|end| end, |_| End::Program(0)))
}

fn shares(plan: &Plan) -> Vec<Share> {
    let share = |(position, mount): (usize, &Mount)| Share {
        tag: hotdesk_setup::tag(position),
        folder: mount.source.clone(),
        read_only: mount.access != Access::Writable,
    };
    plan.apart().map(share).collect()
}

fn group(plan: &Plan) -> Option<Group> {
    let folder = |(position, mount): (usize, &Mount)| (position.to_string(), mount.source.clone());
    let folders: Vec<_> = plan.together().map(folder).collect();
    (!folders.is_empty()).then(|| Group {
        tag: hotdesk_setup::TOGETHER.to_owned(),
        folders,
    })
}

fn read_cmdline(image: &Path) -> Result<String> {
    let path = image.join("cmdline");
    let text =
        fs::read_to_string(&path).with_context(|| format!("cannot read {}", path.display()))?;
    Ok(text.trim().to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use hotdesk_rules::{COPIED, ServiceData};
    use std::fs::File;

    #[test]
    fn the_same_reason_is_only_given_once() {
        let data = ServiceData {
            name: "service",
            title: "the data",
            folder: "/data".into(),
            kept: &[],
            finish: "",
        };
        let all = [
            Kept::Caches(":repo"),
            Kept::Caches("a"),
            Kept::ServiceData(&data),
        ];
        let lost = |kept: &[Kept], list: &[(usize, &str)]| {
            let own = |(position, reason): &(usize, &str)| (*position, (*reason).to_owned());
            let lost: Vec<_> = list.iter().map(own).collect();
            let summary = summarize(&lost, kept).into_iter();
            summary
                .map(|(what, reason)| format!("{what}: {reason}"))
                .collect::<Vec<_>>()
        };
        assert_eq!(lost(&all[..1], &[]), [""; 0]);
        let caches = "the caches of this session: full";
        assert_eq!(lost(&all[..1], &[(0, "full")]), [caches]);
        assert_eq!(lost(&all[..2], &[(0, "full"), (1, "full")]), [caches]);
        let a = "the caches of this session with the key 'a': full";
        assert_eq!(lost(&all[..2], &[(1, "full")]), [a]);
        assert_eq!(
            lost(&all[..2], &[(1, "full"), (0, "gone")]),
            [a, "the caches of this session with the key ':repo': gone"]
        );
        let copied = [Kept::Caches(":repo"), Kept::Caches(COPIED)];
        assert_eq!(
            lost(&copied, &[(1, "full")]),
            ["the caches of this session that new worktrees get a copy of: full"]
        );
        assert_eq!(
            lost(&all, &[(0, "full"), (1, "full"), (2, "full")]),
            ["the caches and the data of this session: full"]
        );
        // With a single key, nobody has to know it.
        let two = [all[0], all[2]];
        assert_eq!(lost(&two, &[(0, "full")]), [caches]);
        assert_eq!(
            lost(&two, &[(1, "full")]),
            ["the data of this session: full"]
        );
    }

    #[test]
    fn a_session_that_just_starts_is_not_odd() {
        let cache = tempfile::tempdir().unwrap();
        let folder = runs(cache.path()).join("1");
        fs::create_dir_all(&folder).unwrap();
        let lock = File::create(folder.join("lock")).unwrap();
        lock.lock().unwrap();
        assert_eq!(lasting_oddities(cache.path(), || {}), [Oddity::Unknown]);
        let describe = || fs::write(folder.join("session.json"), PREPARING).unwrap();
        assert_eq!(lasting_oddities(cache.path(), describe), []);

        // The same for one that has just ended
        // Otherwise, a process that another test is just starting could still hold it for a moment.
        lock.unlock().unwrap();
        assert_eq!(
            lasting_oddities(cache.path(), || {}),
            [Oddity::OnlyFiles(None)]
        );
        let remove = || fs::remove_dir_all(&folder).unwrap();
        assert_eq!(lasting_oddities(cache.path(), remove), []);
    }
}

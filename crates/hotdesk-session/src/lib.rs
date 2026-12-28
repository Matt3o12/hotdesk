//! One session: start a VM, connect the terminal to a program in it, delete the VM. Or a VM that only
//! prepares its own disk for later sessions.

mod console;
mod door;
mod ending;
mod files;
mod names;
mod paste;
mod ports;
mod signals;
mod vm;

use std::{
    cell::RefCell,
    ffi::{OsStr, OsString},
    fmt, fs,
    io::{IsTerminal, stderr},
    os::fd::AsFd,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::Arc,
    thread::sleep,
    time::{Duration, Instant},
};

use anyhow::{Context, Error, Result, anyhow, ensure};
use hotdesk_disk::{Progress, Template};
use hotdesk_notice::notice;
use hotdesk_paste::Input;
use hotdesk_ports::Tunnels;
pub use hotdesk_ports::Wanted;
use hotdesk_rules::{Access, Finish, Kept, Mount, Plan, USER, key_title};
use hotdesk_run::{Run, State as RunState, find, remove_dead};
use hotdesk_running::{Newcomer, PREPARING, Session, new_id};
use hotdesk_ssh::{Client, Connection, Program};
use hotdesk_terminal::Terminal;
use hotdesk_vm::{Backend, Channel, Direction, Disk, Launch, Machine, Share, check_devices};
use rustix::termios::tcgetwinsize;

use crate::door::Door;
use crate::ending::Step;
use crate::files::Files;
use crate::names::Sessions;
use crate::ports::Way;
use crate::{
    console::Console,
    vm::{CacheDisk, End, Vm, store_disk},
};
pub use crate::{
    door::Entrance,
    names::{owner, ports},
    ports::Contact,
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

/// Where the VM opens them
const TUNNELS_SOCKET: &str = "tun.sock";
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
    /// How the session introduces itself to others. Missing for a VM that only prepares its disk.
    pub newcomer: Option<Newcomer>,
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
    /// Those of [`Plan::variables`] that other programs get, which the user starts later in the same VM.
    pub shared_variables: Vec<(String, OsString)>,
    /// A disk with programs for the session. The VM gets a clone, like with [`Setup::prepared`].
    pub programs: Option<Programs>,
    /// Something to find out at the end.
    pub question: Option<Question<'a>>,
    /// The ports of the VM that are available on the host from the start, each of them once. A VM that only prepares its
    /// disk has none.
    pub ports: Vec<Wanted>,
    /// The user can paste the files in these folders without a question. Free of links
    pub allowed: Vec<PathBuf>,
    /// How long a dialog is there before keys count
    pub delay: Duration,
    /// The disks for what the plan keeps. They are not used if there are none.
    pub caches: Option<Caches<'a>>,
}

/// A disk that something in [`Setup::plan`] looks for in the VM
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
    /// Reads the clipboard. Without it, only text can be pasted.
    pub clipboard: Option<PathBuf>,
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
    /// It is an error if the user did not want to wait.
    answer: Option<Result<Vec<u8>>>,
    /// Messages about what the VM has not finished
    unfinished: Vec<String>,
    /// Which disks of [`Plan::kept`] are lost, and why
    lost: Vec<(usize, String)>,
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

/// A disk that a [`Setup`] names was deleted before the VM could start. Nothing has happened yet, so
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
        let folders = "What programs have written last may be missing in your folders";
        let others = setup.plan.finishes.iter().map(|finish| finish.loss);
        let losses = ending::list(std::iter::once(folders).chain(others));
        notice(format!(
            "the VM did not confirm that everything is stored. {losses}"
        ));
    }
    if let Some(Err(_)) = state.answer {
        notice("what the next session should remember is lost, because you did not want to wait");
    }
    for message in &state.unfinished {
        notice(message);
    }
    for (what, reason) in summarize(&state.lost, &setup.plan.kept()) {
        notice(format!(
            "{what} are not saved: {reason}. The next one starts with those from before"
        ));
    }
    // Otherwise, there is another start.
    if !matches!(&result, Err(error) if error.is::<DiskGone>()) {
        signals.begin_step(Step::CLEANING_UP);
    }
    if let (Some(question), Some(Ok(answer))) = (&setup.question, state.answer) {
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

fn runs(cache: &Path) -> PathBuf {
    cache.join("runs")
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
        "the VM needs at least {MIN_MEMORY_MIB} MB of memory"
    );
    Ok(())
}

/// A VM that is about to start, with everything that can fail before that.
struct Prestart {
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

impl Prestart {
    fn new(setup: &Setup, extra: &[Extra], signals: &Signals) -> Result<Self> {
        check_memory(setup.memory_mib)?;
        check_devices(setup.plan.mounts.len(), extra.len())?;
        let stopped = || signals.stop().is_some();
        let runs = runs(&setup.cache);
        if let Err(error) = remove_dead(&runs, &stopped)
            && !stopped()
        {
            // This does not affect a new VM.
            notice(format!("{error:#}"));
        }
        let id = new_id().context("cannot choose an ID for the session")?;
        let describe = |others: &[Vec<u8>]| match &setup.newcomer {
            Some(newcomer) => newcomer.describe(&id, others),
            None => Ok(PREPARING.to_vec()),
        };
        let name = RefCell::default();
        let describe = |others: &[Vec<u8>]| {
            let description = describe(others)?;
            let session = Session::read(&description);
            name.replace(session.map(|session| session.name).unwrap_or_default());
            Ok(description)
        };
        let run = Run::create(&runs, &stopped, &describe)?;
        let folder = run.path();

        let mut disks = vec![Disk {
            path: folder.join("root.img"),
            serial: None,
        }];
        disks.extend(extra.iter().map(|extra| Disk {
            path: folder.join(&extra.file),
            serial: extra.serial.clone(),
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
            shares: shares(setup.plan),
            clock_port: Some(CLOCK_PORT),
            nested: setup.nested,
            translator: setup.translator,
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
    fn start<'a>(
        self,
        setup: &Setup,
        extra: &[Extra],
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
        for extra in extra {
            (extra.create)(&folder.join(&extra.file))?;
        }
        let files = Files::new();
        hotdesk_proxy::start(&folder.join("net.sock"), files.proxy)
            .context("cannot provide a network for the VM")?;
        let tunnels = Tunnels::listen(&folder.join(TUNNELS_SOCKET), files.ports)?;
        *deadline = Instant::now() + START_TIMEOUT;
        let mut run = self.run;
        let console = Console::new(run.start_vm(&self.launch.command)?);
        let ports = match setup.newcomer {
            Some(_) => {
                let way = Way {
                    socket: folder.join(PORTS_SOCKET),
                    greeting: setup.backend.greeting(PORTS_PORT),
                };
                let others = Sessions {
                    cache: setup.cache.clone(),
                    id: self.id,
                };
                let ports = ports::start(
                    &folder,
                    &self.name,
                    others,
                    tunnels,
                    way,
                    &setup.ports,
                    self.door,
                );
                Some(ports?)
            }
            None => None,
        };
        let mut vm = Vm {
            console,
            run,
            signals,
            _ports: ports,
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

/// The disks for a session besides that of the system. Those for `kept` come first, in the same order.
fn extra_disks<'a>(
    setup: &'a Setup,
    caches: Option<&'a Caches>,
    kept: &[Kept<'a>],
) -> Vec<Extra<'a>> {
    let mut extra = Vec::new();
    if let Some(caches) = caches {
        for (position, &kept) in kept.iter().enumerate() {
            extra.push(Extra {
                file: format!("caches-{position}.img"),
                serial: Some(hotdesk_setup::cache_disk(position)),
                create: Box::new(move |disk| (caches.open)(kept, disk)),
            });
        }
    }
    if let Some(Programs { serial, disk }) = &setup.programs {
        extra.push(Extra {
            file: "programs.img".to_owned(),
            serial: Some((*serial).to_owned()),
            create: Box::new(move |target| clone_prepared(disk, target)),
        });
    }
    extra
}

fn run_in_vm(
    setup: &Setup,
    signals: &Signals,
    terminal: &Terminal,
    state: &mut State,
) -> Result<End> {
    let kept = setup.plan.kept();
    let caches = setup.caches.as_ref().filter(|_| !kept.is_empty());
    ensure!(
        caches.is_some() || kept.is_empty(),
        "there is no disk for the caches"
    );
    let title = caches.map(|_| title(&kept));
    let title = title.as_deref();
    let extra = extra_disks(setup, caches, &kept);
    let prestart = Prestart::new(setup, &extra, signals)?;
    let cache_disks: Vec<_> = extra
        .iter()
        .take(kept.len())
        .map(|extra| CacheDisk {
            path: prestart.run.path().join(&extra.file),
        })
        .collect();
    let program = Program {
        id: String::new(),
        command: setup.command.clone(),
        folder: Some(setup.current.clone()),
        environment: setup.plan.variables.clone(),
        terminal: terminal.is_interactive(),
    };
    let login = prestart.run.path().join("connected");
    let connection = prestart.connection.clone();
    let root = prestart.root.clone();
    let door = Arc::clone(&prestart.door);
    // This can fail because of what the user has asked for. Find out before the slow part.
    let ssh_command = connection.command(&program, Some(&login))?;

    let mut deadline = Instant::now();
    let mut vm = match prestart.start(setup, &extra, signals, &mut deadline) {
        Ok(vm) => vm,
        Err(end) => return Ok(end),
    };
    let_others_in(setup, vm.run.path(), &door)?;
    let pasted = vm.run.path().join("pasted");
    let (mut client, mut input) = start_program(setup, ssh_command, &connection, &program, pasted)?;
    let end = vm
        .wait_for_program(&mut client, (&connection, &program), &login, deadline)
        .unwrap_or_else(|end| end);
    // Other programs in the VM end before it stores everything.
    door.close();
    state.connected = login.exists();
    signals.set_vm(vm.run.vm_process()?);
    signals.begin_step(if state.connected {
        Step::storing(title, &setup.plan.finishes)
    } else {
        Step::CLEANING_UP
    });
    // A dialog stops the connection, which could then not end by itself and would have to be killed.
    if let Some(input) = &mut input {
        input.stop();
    }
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
    let flushed = match end {
        End::Program(_) | End::Stopped => vm.flush(setup.plan, &root),
        End::VmLost(_) => Err(anyhow!("the VM was lost")),
    };
    state.unsaved = flushed.is_err();
    // Otherwise, the VM does not answer.
    if !state.unsaved {
        let parts = flushed.as_deref().unwrap_or_default();
        if let Some(question) = &setup.question {
            signals.begin_step(Step::asking(title, parts));
            state.answer = vm.answer(question.script, &root);
        }
        state.unfinished = finish_parts(parts, title, &mut vm, &root, signals);
        signals.begin_step(title.map_or(Step::CLEANING_UP, Step::saving));
    }
    // This stops everything in the VM, so it comes last.
    if let Some(caches) = caches {
        let keep = |position: usize, disk: &Path| match kept.get(position) {
            Some(kept) => (caches.keep)(*kept, disk),
            None => Ok(()),
        };
        let what = title.unwrap_or_default();
        let lost =
            flushed.and_then(|_| vm.save_caches(setup.plan, &root, &cache_disks, what, &keep));
        state.lost = match lost {
            Ok(lost) => lost
                .into_iter()
                .map(|(position, reason)| (position, format!("{reason:#}")))
                .collect(),
            Err(reason) => (0..kept.len())
                .map(|position| (position, format!("{reason:#}")))
                .collect(),
        };
        // Otherwise, nobody has said yet what is lost.
        if !state.unsaved && state.lost.is_empty() {
            signals.begin_step(Step::CLEANING_UP);
        }
    }
    Ok(end)
}

/// From now on, the user can run other programs in the VM.
fn let_others_in(setup: &Setup, folder: &Path, door: &Door) -> Result<()> {
    let Some(newcomer) = &setup.newcomer else {
        return Ok(());
    };
    let max = Files::new().programs;
    let clients = hotdesk_relay::listen(
        &folder.join(LATER_SOCKET),
        folder.join(SSH_SOCKET),
        setup.backend.greeting(SSH_PORT),
        // Each can need another one for a moment.
        2 * max,
    )?;
    door.open(&newcomer.project, &setup.shared_variables, clients, max)
}

/// Connects the user's terminal to the program. `pasted` is a folder for copies of what the user pastes.
fn start_program(
    setup: &Setup,
    mut ssh: Command,
    connection: &Connection,
    program: &Program,
    pasted: PathBuf,
) -> Result<(Client, Option<Input>)> {
    let tools = &setup.tools;
    let clipboard = tools.clipboard.as_ref().filter(|_| program.terminal);
    let input =
        clipboard.and_then(|program| paste::watch(program, pasted, connection, setup, &mut ssh));
    let client = Client::start(&mut ssh)?;
    if let Some(input) = &input {
        input.start(client.0.id());
    }
    Ok((client, input))
}

/// `title` stands for what the session saves after this, if anything. Returns messages about what is not finished.
fn finish_parts(
    parts: &[&Finish],
    title: Option<&str>,
    vm: &mut Vm,
    root: &Connection,
    signals: &Signals,
) -> Vec<String> {
    let messages = parts.iter().enumerate().filter_map(|(position, part)| {
        let others = parts.get(position + 1..).unwrap_or_default();
        signals.begin_step(Step::finishing(part, others, title));
        let reason = vm.finish_part(part, root).err()?;
        let Finish { title, loss, .. } = part;
        Some(format!(
            "{title} is not saved completely: {reason:#}. {loss}"
        ))
    });
    messages.collect()
}

fn prepare_in_vm(setup: &Setup, preparation: &Preparation, signals: &Signals) -> Result<End> {
    ensure!(
        setup.plan.kept().is_empty(),
        "a VM that prepares its disk must not see caches"
    );
    let clone_other = |original: &PathBuf| Extra {
        file: "other.img".to_owned(),
        serial: None,
        create: Box::new({
            let original = original.clone();
            move |target| clone_prepared(&original, target)
        }),
    };
    let extra: Vec<_> = preparation.other_disk.iter().map(clone_other).collect();
    let prestart = Prestart::new(setup, &extra, signals)?;
    let mut environment = setup.plan.variables.clone();
    if let Ok(size) = tcgetwinsize(stderr()) {
        environment.push(("COLUMNS".to_owned(), size.ws_col.to_string().into()));
    }
    let program = Program {
        id: String::new(),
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
    let mut ssh_command = connection.command(&program, Some(&login))?;
    ssh_command
        .stdin(Stdio::null())
        .stdout(stderr().as_fd().try_clone_to_owned()?);

    let mut deadline = Instant::now();
    let mut vm = match prestart.start(setup, &extra, signals, &mut deadline) {
        Ok(vm) => vm,
        Err(end) => return Ok(end),
    };
    let mut client = Client::start(&mut ssh_command)?;
    let end = vm.wait_for_program(&mut client, (&connection, &program), &login, deadline);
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
        drop(lock);
        assert_eq!(
            lasting_oddities(cache.path(), || {}),
            [Oddity::OnlyFiles(None)]
        );
        let remove = || fs::remove_dir_all(&folder).unwrap();
        assert_eq!(lasting_oddities(cache.path(), remove), []);
    }
}

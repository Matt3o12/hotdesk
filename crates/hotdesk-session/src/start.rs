//! The start of a VM, whatever it is for.

use std::{
    cell::RefCell,
    fs,
    path::{Path, PathBuf},
    process::Command,
    sync::Arc,
    time::{Duration, Instant},
};

use anyhow::{Context, Result};
use hotdesk_notice::notice;
use hotdesk_ports::Tunnels;
use hotdesk_rules::{Access, Kept, Mount, Plan, USER};
use hotdesk_run::{Run, remove_dead};
use hotdesk_running::{PREPARING, Session, new_id};
use hotdesk_ssh::{Connection, Program};
use hotdesk_vm::{Channel, Direction, Disk, Group, Launch, Machine, Share, check_devices};
use tracing::{debug, info};

use crate::{
    DISK, DiskGone, Programs, Setup, Signals, check_memory,
    console::Console,
    files::Files,
    ports::{self, Way},
    running::runs,
    session::{Caches, UserSession},
    vm::{End, Vm, login},
};

// What the image promises, see nix/vm-image/default.nix.
pub const SSH_PORT: u32 = 22;
const CLOCK_PORT: u32 = 1024;
const PROXY_PORT: u32 = 1080;
const PORTS_PORT: u32 = 1081;
const TUNNELS_PORT: u32 = 1082;
/// On the kernel's command line. The VM drops cached files while it is idle.
const RETURN_MEMORY: &str = " hotdesk.return-memory";

/// Asks the VM for connections to ports of its programs. Not longer than the names of the other sockets.
const PORTS_SOCKET: &str = "fwd.sock";

/// Where the VM opens them
const TUNNELS_SOCKET: &str = "tun.sock";

/// Runs programs in the VM.
pub const SSH_SOCKET: &str = "ssh.sock";

/// The same for programs that the user starts later. Whatever happens to those does not affect the VM.
pub const LATER_SOCKET: &str = "sub.sock";

/// The same for the main program, whose ssh is suspended during a dialog, or waits for a terminal that takes nothing.
const MAIN_SOCKET: &str = "run.sock";

/// Where the main program opens files in the user's editor
pub const EDITOR_SOCKET: &str = "ed.sock";

/// Where the VM says that the main program has stopped itself
pub const STOPS_SOCKET: &str = "stp.sock";

/// From the start of the VM's process until the login has succeeded. Usually this takes less than a second, also on a busy
/// computer, so something is wrong if it does not. Whatever can take longer has to happen before or after that.
pub const START_TIMEOUT: Duration = Duration::from_secs(20);

type Create<'a> = Box<dyn Fn(&Path) -> Result<()> + 'a>;

/// A disk besides that of the system.
pub struct Extra<'a> {
    /// The name of its file
    pub file: String,
    pub serial: Option<String>,
    pub create: Create<'a>,
}

/// A VM that is about to start, with everything that can fail before that.
pub struct Prestart<'a> {
    setup: &'a Setup<'a>,
    plan: &'a Plan,
    extra: Vec<Extra<'a>>,
    /// Missing for a VM in which no user works
    session: Option<&'a UserSession<'a>>,
    /// Of the session
    id: String,
    /// Empty if this only prepares something
    name: String,
    pub run: Run,
    launch: Launch,
    connection: Connection,
    root: Connection,
}

impl<'a> Prestart<'a> {
    pub fn new(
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
        let mut cmdline = read_cmdline(&setup.image)?;
        if setup.return_memory {
            cmdline.push_str(RETURN_MEMORY);
        }
        let machine = Machine {
            owner: run.lock(),
            kernel: setup.kernel.clone(),
            cmdline,
            cpus: setup.cpus,
            memory_mib: setup.memory_mib,
            return_memory: setup.return_memory,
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
        })
    }

    /// Starts to pass on the connection of the main program, so that it does not hold up any other, and returns the command
    /// that uses it. Only possible once, because it creates the socket for that. Fails if the user has asked for something
    /// that is not possible, which is better known before the slow part.
    pub fn relay_main_program(&self, program: &Program) -> Result<Command> {
        let direct = self.connection.clone();
        let relayed = Connection {
            socket: self.run.path().join(MAIN_SOCKET),
            greeting: None,
            ..direct.clone()
        };
        let command = relayed.command(program, Some(&login(&self.run)))?;
        hotdesk_relay::listen(&relayed.socket, direct.socket, direct.greeting, 1)?;
        Ok(command)
    }

    /// Where the extra disks are, in the same order
    pub fn disks(&self) -> impl Iterator<Item = PathBuf> {
        let folder = self.run.path();
        self.extra.iter().map(|extra| folder.join(&extra.file))
    }

    /// Creates the disks, starts the VM and prepares it for programs.
    pub fn start(self, signals: &Signals) -> Result<Vm<'_>, End> {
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
        let door = Arc::default();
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
                    Arc::clone(&door),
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
        let mut run = self.run;
        let console = Console::new(run.start_vm(&self.launch.command)?);
        let mut vm = Vm {
            console,
            run,
            signals,
            connection: self.connection,
            root: self.root,
            // Everything before this can take as long as it needs.
            deadline: start + START_TIMEOUT,
            door,
            _ports: ports,
            _open: self.launch.open,
        };
        vm.wait_until_ready()?;
        debug!("the VM has booted after {:.1?}", start.elapsed());
        vm.set_up(self.plan)?;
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
pub fn extra_disks<'a>(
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

pub fn program_disks(programs: &[Programs]) -> impl Iterator<Item = Extra<'_>> {
    let programs = programs.iter().enumerate();
    programs.map(|(position, Programs { serial, disk })| Extra {
        file: format!("programs-{position}.img"),
        serial: Some((*serial).to_owned()),
        create: Box::new(move |target| clone_prepared(disk, target)),
    })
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

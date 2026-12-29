//! Ports of the host that lead to a VM. Only the host itself can reach them.
//!
//! What arrives from the VM is not trusted. Every connection has threads of its own, so one that is slow, broken or
//! even panics does not affect the others.
//!
//! Several sessions can have the same port in their VMs. The first one gets it on the host, too, and the others only get
//! the connections that ask for their name. When the first one ends, the others go on with that, on the same sockets.

mod address;
mod connections;
mod shared;
mod tunnel;
mod waiting;
mod welcome;

use std::{
    collections::BTreeSet,
    io,
    net::{TcpListener, TcpStream},
    os::{
        fd::{AsFd, BorrowedFd, OwnedFd},
        unix::net::UnixStream,
    },
    sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError, Weak},
    thread::{Builder, JoinHandle, sleep},
    time::{Duration, Instant},
};

use anyhow::{Context, Result, ensure};

pub use crate::{address::preview, shared::Shared, tunnel::Tunnels};
use crate::{
    address::{Place, take, take_all, take_next},
    connections::{Connections, wait_until_closed},
    shared::{end, has_ended, wait},
    waiting::{Places, Waiting},
    welcome::Welcome,
};

/// For all ports of a session together. Further connections wait until another has ended. This has nothing to do with the
/// connections that programs in the VM open, so a busy server does not take their places.
const MAX_CONNECTIONS: usize = 200;

/// Connections that have not shown yet which session they are for, or that wait for a place there. If there are more, the
/// one that has been silent for the longest time is broken off. With the other ones, not more than the VM allows.
const MAX_WAITING: usize = 200;

/// If there are only few files, this many can still wait, because most of them need only one. If all needed more, they would
/// use a part of what the session keeps for other things.
const MIN_WAITING: usize = 40;

/// Tunnels that have not shown yet what they belong to
const UNKNOWN_PER_CONNECTION: usize = 2;

/// Open files for one connection: the client and the tunnel, a copy of each, and the question to the VM
const FILES_PER_CONNECTION: usize = 5 + UNKNOWN_PER_CONNECTION;

/// The same as long as it waits: the client, the tunnel and the question to the VM
const FILES_PER_WAITING: usize = 3 + UNKNOWN_PER_CONNECTION;

/// How many files all connections of a session have open at most
pub const FILES: usize = MAX_CONNECTIONS * FILES_PER_CONNECTION + MAX_WAITING * FILES_PER_WAITING;

/// After an error that probably comes from too many open files
const PAUSE: Duration = Duration::from_millis(50);

/// How long to wait before looking again whether there is a free place. Meanwhile, only a few more connections fit.
const FULL_PAUSE: Duration = Duration::from_millis(2);

/// When to ask the others for their sockets. The one that has them may only just be starting.
const TRIES: [Duration; 5] = [
    Duration::ZERO,
    Duration::from_millis(500),
    Duration::from_secs(1),
    Duration::from_secs(2),
    Duration::from_secs(4),
];

/// How long the end waits for connections that are just being handed over. That takes a few milliseconds, or up to
/// 100 ms if a client has only just connected and says nothing yet. It only takes longer if the other session hangs.
const MAX_HANDING_OVER: Duration = Duration::from_millis(300);

/// How long to wait for ports that are just being closed. Closing one takes not much longer than handing over, and
/// whoever has asked does not wait for long either.
const MAX_CLOSING: Duration = Duration::from_secs(1);

const STACK: usize = 256 << 10;

/// Opens a new connection to `hotdesk-bridge` in the VM.
type Connect = dyn Fn() -> io::Result<UnixStream> + Send + Sync;

/// Why a session does not take a connection, for the user. The connection then still belongs to whoever has asked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refusal {
    /// It leads nowhere.
    Missing(String),
    /// It could work later.
    Unavailable(String),
    /// There is no place at the moment.
    Full(String),
}

/// The sessions that run at the same time. All of this can take a short time.
pub trait Others: Send + Sync {
    /// Of this session. No other one ever has the same.
    fn id(&self) -> &str;

    /// Lets the session with this name [take](Ports::take) a connection for this port of its VM.
    fn hand_over(&self, name: &str, port: u16, client: BorrowedFd) -> Result<(), Refusal>;

    /// Lets the session with this ID [take back](Ports::take_back) a connection that has arrived at this port of the host.
    fn give_back(&self, id: &str, port: u16, client: BorrowedFd) -> Result<(), Refusal>;

    /// What another session [shares](Ports::share) for this port of the host
    fn share(&self, port: u16) -> Option<Shared>;

    /// Where a browser finds all sessions, including this one
    fn addresses(&self) -> Vec<String>;
}

/// A port of the VM that should be available on the host
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Wanted {
    pub vm: u16,
    /// Nobody looks at requests, and no other session gets a name there.
    pub exclusive: bool,
}

/// All ports of the host that lead to one VM
pub struct Ports(Arc<Inner>);

struct Inner {
    /// Of the session
    name: String,
    connect: Box<Connect>,
    tunnels: Tunnels,
    others: Box<dyn Others>,
    open: Mutex<Vec<Entry>>,
    places: Arc<Places>,
    waiting: Arc<Waiting>,
    /// The ports of the host that this session has had
    had: Mutex<BTreeSet<u16>>,
}

/// A port that is open, or was
struct Entry {
    port: Weak<Port>,
    /// Is there until the port of the host is free again, so a bit longer than the port.
    sockets: Weak<()>,
}

/// A port of the VM that is available on the host. When the last copy is dropped, it is closed, and with it all of its
/// connections.
pub struct Port {
    pub vm: u16,
    pub host: u16,
    /// Has no names at all
    pub exclusive: bool,
    connections: Arc<Connections>,
    welcome: Arc<Welcome>,
    shared: Arc<Shared>,
    names: Mutex<Names>,
    /// Dropping it ends the thread.
    stop: Mutex<Option<OwnedFd>>,
    thread: Option<JoinHandle<()>>,
    /// Says that the sockets are closed, so it has to be dropped after them, as the last one.
    _sockets: Arc<()>,
}

/// Whether the name of the session leads to a port of the VM under the same number
enum Names {
    /// Not if the port of the host has another number. That one also has the name.
    No,
    /// The others are just being asked.
    Trying,
    /// Not yet. The others are asked again.
    Later,
    Yes(Arc<Shared>),
}

impl Port {
    /// The port of the host under which a browser finds this one with the name of the session
    pub fn named(&self) -> Option<u16> {
        match *self.names() {
            _ if self.exclusive => None,
            Names::Yes(_) => Some(self.vm),
            _ => Some(self.host),
        }
    }

    /// The same, but waits a short time if the others are just being asked.
    pub fn settled_name(&self, limit: Duration) -> Option<u16> {
        let start = Instant::now();
        while matches!(*self.names(), Names::Trying) && start.elapsed() < limit {
            sleep(Duration::from_millis(1));
        }
        self.named()
    }

    /// Accepts no further connections. If other sessions have a name here, they do it from now on. Returns whether the
    /// port was still open.
    fn stop(&self) -> bool {
        let stop = self
            .stop
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        let was_open = stop.is_some();
        drop(stop);
        self.connections.stop_accepting();
        was_open
    }

    fn names(&self) -> MutexGuard<'_, Names> {
        self.names.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl Ports {
    /// `connect` opens a new connection to `hotdesk-bridge` in the VM. It must not wait for long. `name` is that of the
    /// session.
    pub fn new(
        name: String,
        tunnels: Tunnels,
        connect: impl Fn() -> io::Result<UnixStream> + Send + Sync + 'static,
        others: impl Others + 'static,
    ) -> Self {
        let (max, max_waiting) = (tunnels.max_connections, tunnels.max_waiting);
        Self(Arc::new(Inner {
            name,
            connect: Box::new(connect),
            tunnels,
            others: Box::new(others),
            open: Mutex::default(),
            places: Places::new(max),
            waiting: Waiting::new(max_waiting),
            had: Mutex::default(),
        }))
    }

    /// Makes a port available. Without a port of the host, it gets the one with the same number, or the next free one.
    /// If it is already available there, this only returns another copy.
    ///
    /// If this session has already had the port, and other sessions still have their names there, it gets it back. It never
    /// gets one that belonged to another session.
    pub fn open(&self, wanted: Wanted, host: Option<u16>) -> Result<Arc<Port>> {
        let Wanted { vm, exclusive } = wanted;
        let fits = |port: &Arc<Port>| port.vm == vm && host.is_none_or(|host| port.host == host);
        let check = |port: Arc<Port>| {
            // Somebody else has opened it, and maybe relies on the names.
            ensure!(
                port.exclusive || !exclusive,
                "port {vm} is already available as localhost:{}, but not exclusively",
                port.host
            );
            Ok(port)
        };
        if let Some(port) = self.0.ports().into_iter().find(fits) {
            return check(port);
        }
        // This can take a moment, and the others can ask us at the same time. They keep their names there.
        let before = (!exclusive).then(|| self.0.get_back(host.unwrap_or(vm)));
        let mut open = self.0.lock_settled();
        if let Some(port) = open.iter().filter_map(Entry::port).find(fits) {
            return check(port);
        }
        // Somebody else can have opened that one for another port of the VM in the meantime.
        let is_open = |number| {
            let mut ports = open.iter().filter_map(Entry::port);
            ports.any(|port| port.host == number)
        };
        let before = before.flatten().filter(|place| !is_open(place.port));
        let place = match (before, host) {
            (Some(place), _) => place,
            (None, Some(host)) => take(host, vm)?,
            (None, None) => take_next(vm)?,
        };
        self.0.serve(wanted, place, &mut open)
    }

    /// The same for several ports without a wish for the host, in the same order. Each of them must be there only once.
    pub fn open_all(&self, ports: &[Wanted]) -> Vec<Result<Arc<Port>>> {
        let mut open = self.0.lock();
        let numbers: Vec<_> = ports.iter().map(|wanted| wanted.vm).collect();
        let places = ports.iter().zip(take_all(&numbers));
        places
            .map(|(wanted, place)| self.0.serve(*wanted, place?, &mut open))
            .collect()
    }

    /// Breaks off all connections, and waits a short time until the clients know it. Call this before the process ends.
    pub fn end(&self) {
        let ports = self.0.ports();
        for port in &ports {
            port.stop();
        }
        self.0.finish_handing_over();
        let clients: Vec<_> = ports
            .iter()
            .flat_map(|port| port.connections.end())
            .collect();
        wait_until_closed(&clients);
    }

    /// Sorted by their number in the VM. The ports of the host that are not in it are free again.
    pub fn list(&self) -> Vec<Arc<Port>> {
        let open = self.0.lock_settled();
        let mut ports: Vec<_> = open.iter().filter_map(Entry::port).collect();
        drop(open);
        ports.sort_by_key(|port| (port.vm, port.host));
        ports
    }

    /// Serves a connection for this port of the VM that has arrived at another session.
    pub fn take(&self, vm: u16, client: TcpStream) -> Result<(), Refusal> {
        self.0.take(vm, client)
    }

    /// Treats a connection as if it had arrived at our port of the host. Another session has accepted it, because it still
    /// has the sockets from before.
    pub fn take_back(&self, port: u16, client: TcpStream) -> Result<(), Refusal> {
        let ports = self.0.ports();
        let mut ports = ports.iter().filter(|open| !open.exclusive);
        let Some(port) = ports.find(|open| open.host == port) else {
            return Err(Refusal::Missing(format!("port {port} is not open")));
        };
        if !self.0.waiting.has_room() {
            return Err(Refusal::Full("there are too many connections".to_owned()));
        }
        port.welcome.start(client);
        Ok(())
    }

    /// The sockets for this port of the host, if we have them
    pub fn share(&self, port: u16) -> Option<Arc<Shared>> {
        let ports = self.0.ports();
        ports
            .iter()
            .filter(|open| !open.exclusive)
            .find_map(|open| {
                if open.host == port {
                    return Some(Arc::clone(&open.shared));
                }
                match &*open.names() {
                    Names::Yes(shared) if open.vm == port => Some(Arc::clone(shared)),
                    _ => None,
                }
            })
    }
}

impl Inner {
    fn lock(&self) -> MutexGuard<'_, Vec<Entry>> {
        self.open.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The same, but waits a short time if ports are just being closed.
    fn lock_settled(&self) -> MutexGuard<'_, Vec<Entry>> {
        let start = Instant::now();
        loop {
            let open = self.lock();
            if start.elapsed() > MAX_CLOSING || !open.iter().any(Entry::is_closing) {
                return open;
            }
            // Closing may need the lock.
            drop(open);
            sleep(Duration::from_millis(1));
        }
    }

    fn ports(&self) -> Vec<Arc<Port>> {
        self.lock().iter().filter_map(Entry::port).collect()
    }

    /// Waits a short time for connections that may belong to another session. Before this, their port must be stopped.
    fn finish_handing_over(&self) {
        let start = Instant::now();
        while self.waiting.is_busy() && start.elapsed() < MAX_HANDING_OVER {
            sleep(Duration::from_millis(1));
        }
    }

    /// This port of the VM, which can be exclusive only if there is no other one
    fn find(&self, vm: u16) -> Option<Arc<Port>> {
        let ports = self.ports().into_iter().filter(|port| port.vm == vm);
        ports.min_by_key(|port| port.exclusive)
    }

    fn had(&self) -> MutexGuard<'_, BTreeSet<u16>> {
        self.had.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The sockets of a port of the host that nobody has had after us
    fn get_back(&self, port: u16) -> Option<Place> {
        if !self.had().contains(&port) || self.ports().iter().any(|open| open.host == port) {
            return None;
        }
        let shared = self.others.share(port)?;
        (shared.owner_id == self.others.id()).then_some(Place {
            port,
            listeners: shared.listeners,
            reserved: shared.reserved,
        })
    }

    fn serve(
        self: &Arc<Self>,
        Wanted { vm, exclusive }: Wanted,
        place: Place,
        open: &mut Vec<Entry>,
    ) -> Result<Arc<Port>> {
        let (stop, owner) = end().context("cannot open a port")?;
        let host = place.port;
        let shared = Arc::new(Shared {
            owner_id: self.others.id().to_owned(),
            owner,
            listeners: place.listeners,
            reserved: place.reserved,
        });
        let connections = Arc::new(Connections::default());
        let welcome = Arc::new(Welcome {
            inner: Arc::clone(self),
            port: host,
            vm: Some(vm),
            owner: OnceLock::new(),
            connections: Arc::clone(&connections),
        });
        let accepting = Arc::clone(&welcome);
        let theirs = Arc::clone(&shared);
        let thread = Builder::new()
            .name("port".to_owned())
            .stack_size(STACK)
            .spawn(move || accepting.run(&theirs.listeners, &theirs.owner, exclusive))
            .context("cannot start a thread for a port")?;
        let sockets = Arc::new(());
        let port = Arc::new(Port {
            vm,
            host,
            exclusive,
            connections,
            welcome,
            shared,
            names: Mutex::new(Names::No),
            stop: Mutex::new(Some(stop)),
            thread: Some(thread),
            _sockets: Arc::clone(&sockets),
        });
        self.join(&port);
        if !exclusive {
            self.had().insert(host);
        }
        open.retain(|entry| entry.sockets.strong_count() > 0);
        open.push(Entry {
            port: Arc::downgrade(&port),
            sockets: Arc::downgrade(&sockets),
        });
        Ok(port)
    }

    /// If this port has another number on the host, another session may have the right one. Then the name of ours also has
    /// to work there. Does not wait for it.
    fn join(self: &Arc<Self>, port: &Arc<Port>) {
        if port.vm == port.host || port.exclusive {
            return;
        }
        let mut names = port.names();
        if !matches!(*names, Names::No) {
            return;
        }
        *names = Names::Trying;
        let welcome = Welcome {
            inner: Arc::clone(self),
            port: port.vm,
            vm: None,
            owner: OnceLock::new(),
            connections: Arc::clone(&port.connections),
        };
        let (weak, ours) = (Arc::downgrade(port), Arc::downgrade(&port.shared));
        let thread = Builder::new()
            .name("names".to_owned())
            .stack_size(STACK)
            .spawn(move || Arc::new(welcome).run_names(&weak, &ours));
        if thread.is_err() {
            *names = Names::No;
        }
    }
}

impl Entry {
    fn port(&self) -> Option<Arc<Port>> {
        self.port.upgrade()
    }

    fn is_closing(&self) -> bool {
        // In this order, because the sockets are gone last.
        self.port.strong_count() == 0 && self.sockets.strong_count() > 0
    }
}

impl Drop for Port {
    fn drop(&mut self) {
        // The end of the session has already waited, for all of its ports at once.
        if self.stop() {
            self.welcome.inner.finish_handing_over();
        }
        if let Some(thread) = self.thread.take() {
            // It never waits for a connection, so this takes no time.
            let _ = thread.join();
        }
        self.connections.end();
    }
}

impl Welcome {
    /// Accepts connections until the other end of `stopped` is closed. Only starts a thread for each, because macOS refuses
    /// further ones as soon as 128 wait.
    ///
    /// For an exclusive port, nobody has to look at them. So as long as there is no place in the VM, they stay outside.
    fn run(self: Arc<Self>, listeners: &[TcpListener], stopped: &OwnedFd, exclusive: bool) {
        let vm = self.vm.filter(|_| exclusive);
        let mut is_full = false;
        loop {
            let listeners = if is_full { &[] } else { listeners };
            let mut files = vec![stopped.as_fd()];
            files.extend(listeners.iter().map(AsFd::as_fd));
            let Ok(ready) = wait(&files, is_full.then_some(FULL_PAUSE)) else {
                // There is no memory.
                sleep(PAUSE);
                continue;
            };
            let mut ready = ready.into_iter();
            if ready.next() == Some(true) {
                return;
            }
            is_full = false;
            for (listener, _) in listeners.iter().zip(ready).filter(|(_, ready)| *ready) {
                let place = vm.and_then(|vm| Some((vm, self.inner.places.take()?)));
                is_full = match vm {
                    Some(_) => place.is_none(),
                    None => !self.inner.waiting.has_room(),
                };
                if is_full {
                    break;
                }
                let accept = || -> io::Result<()> {
                    let (client, _) = listener.accept()?;
                    match place {
                        // If there cannot be another thread, this closes the connection.
                        Some((vm, place)) => {
                            let _ = self.inner.start(&self.connections, vm, client, place);
                        }
                        None => self.start(client),
                    }
                    Ok(())
                };
                match self.connections.accept(accept) {
                    None => return,
                    Some(Ok(())) => {}
                    // It is gone already, or another session was faster.
                    Some(Err(error)) if error.kind() == io::ErrorKind::WouldBlock => {}
                    // Probably, there are too many open files.
                    Some(Err(_)) => sleep(PAUSE),
                }
            }
        }
    }

    /// Gets the sockets for this port from another session, and accepts connections there once the owner of the port is
    /// gone. Ends with our port.
    fn run_names(self: Arc<Self>, port: &Weak<Port>, ours: &Weak<Shared>) {
        // Holding our own sockets would keep the port open.
        let stopped = ours.upgrade().and_then(|ours| ours.owner.try_clone().ok());
        let Some(stopped) = stopped else {
            return;
        };
        for pause in TRIES {
            if has_ended(&stopped, pause) {
                return;
            }
            let Some(shared) = self.inner.others.share(self.port) else {
                if let Some(port) = port.upgrade() {
                    *port.names() = Names::Later;
                }
                continue;
            };
            let _ = self.owner.set(shared.owner_id.clone());
            let shared = Arc::new(shared);
            match port.upgrade() {
                Some(port) => *port.names() = Names::Yes(Arc::clone(&shared)),
                None => return,
            }
            let files = [stopped.as_fd(), shared.owner.as_fd()];
            while let Ok(ready) = wait(&files, None) {
                match ready[..] {
                    [true, _] => return,
                    [_, true] => return self.run(&shared.listeners, &stopped, false),
                    _ => {}
                }
            }
            return;
        }
        if let Some(port) = port.upgrade() {
            *port.names() = Names::No;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::address::tests::free;
    use hotdesk_chunks::{Reader, pass_on};
    use std::{
        io::{Read, Write},
        net::Shutdown,
        sync::mpsc::{Receiver, channel},
        thread::spawn,
    };

    pub const PATIENCE: Duration = Duration::from_secs(20);

    /// For tests that take all places. All tests share one process, and each connection has five threads here, with those
    /// of the program and the VM. On a Mac with little memory, a process can only have 2048, so only few tests can use all
    /// [`FILES`].
    pub const FEW_FILES: usize = FILES / 10;

    /// The places with [`FEW_FILES`]
    pub const FEW_CONNECTIONS: usize = MAX_CONNECTIONS / 10;

    pub const fn shared(vm: u16) -> Wanted {
        Wanted {
            vm,
            exclusive: false,
        }
    }

    /// There are none.
    struct Nobody;

    impl Others for Nobody {
        fn id(&self) -> &'static str {
            "me"
        }

        fn hand_over(&self, name: &str, _: u16, _: BorrowedFd) -> Result<(), Refusal> {
            Err(Refusal::Missing(format!("there is no session '{name}'")))
        }

        fn give_back(&self, _: &str, _: u16, _: BorrowedFd) -> Result<(), Refusal> {
            Err(Refusal::Missing(String::new()))
        }

        fn share(&self, _: u16) -> Option<Shared> {
            None
        }

        fn addresses(&self) -> Vec<String> {
            vec!["http://me.hotdesk.localhost:3000".to_owned()]
        }
    }

    fn new(
        tunnels: Tunnels,
        connect: impl Fn() -> io::Result<UnixStream> + Send + Sync + 'static,
    ) -> Ports {
        Ports::new("me".to_owned(), tunnels, connect, Nobody)
    }

    /// Pairs of the port in the VM and that on the host
    fn list(ports: &Ports) -> Vec<(u16, u16)> {
        let ports = ports.list();
        ports.iter().map(|port| (port.vm, port.host)).collect()
    }

    /// Opens connections to a VM that is not there. `serve` is a program that listens on every port, except for 81.
    pub fn vm(
        files: usize,
        serve: impl Fn(u16, TcpStream) + Send + Sync + 'static,
    ) -> (
        Tunnels,
        impl Fn() -> io::Result<UnixStream> + Send + Sync + 'static,
    ) {
        let folder = tempfile::tempdir().unwrap();
        let socket = folder.path().join("s");
        let tunnels = Tunnels::listen(&socket, files).unwrap();
        let serve = Arc::new(serve);
        let connect = move || {
            let (host, mut asked) = UnixStream::pair()?;
            let serve = Arc::clone(&serve);
            let socket = folder.path().join("s");
            spawn(move || -> io::Result<()> {
                let (mut port, mut secret) = ([0; 2], [0; 16]);
                asked.read_exact(&mut port)?;
                asked.read_exact(&mut secret)?;
                let port = u16::from_be_bytes(port);
                if port == 81 {
                    return asked.write_all(&[0]);
                }
                let mut tunnel = UnixStream::connect(&socket)?;
                tunnel.write_all(&secret)?;
                asked.write_all(&[1])?;
                let listener = TcpListener::bind("127.0.0.1:0")?;
                let bridge = TcpStream::connect(listener.local_addr()?)?;
                let (program, _) = listener.accept()?;
                spawn(move || serve(port, program));
                pass_on(&bridge, &tunnel, Reader::of(&tunnel))
            });
            Ok(host)
        };
        (tunnels, connect)
    }

    /// The program answers with the number of the port, and then sends everything back. Says when a connection has
    /// ended.
    fn ports() -> (Ports, Receiver<u16>) {
        ports_with(FILES)
    }

    fn ports_with(files: usize) -> (Ports, Receiver<u16>) {
        let (sender, ended) = channel();
        let (tunnels, connect) = vm(files, move |port, mut client: TcpStream| {
            client.write_all(&port.to_be_bytes()).unwrap();
            let mut buffer = [0; 100];
            while let Ok(length @ 1..) = client.read(&mut buffer) {
                client.write_all(&buffer[..length]).unwrap();
            }
            // The test may be over.
            let _ = sender.send(port);
        });
        (new(tunnels, connect), ended)
    }

    fn connect(host: &str, port: u16) -> io::Result<(TcpStream, u16)> {
        let mut client = TcpStream::connect((host, port))?;
        client.set_read_timeout(Some(PATIENCE))?;
        let mut answer = [0; 2];
        client.read_exact(&mut answer)?;
        Ok((client, u16::from_be_bytes(answer)))
    }

    #[test]
    fn both_addresses_lead_to_the_vm() {
        let (ports, ended) = ports();
        let host = free();
        let port = ports.open(shared(3000), Some(host)).unwrap();
        assert_eq!((port.vm, port.host), (3000, host));
        for address in ["127.0.0.1", "::1"] {
            let (mut client, vm) = connect(address, host).unwrap();
            assert_eq!(vm, 3000);
            client.write_all(b"hello").unwrap();
            client.shutdown(Shutdown::Write).unwrap();
            let mut answer = String::new();
            client.read_to_string(&mut answer).unwrap();
            assert_eq!(answer, "hello");
            assert_eq!(ended.recv_timeout(PATIENCE), Ok(3000));
        }
    }

    #[test]
    fn a_port_is_open_as_long_as_somebody_needs_it() {
        let (ports, ended) = ports();
        let host = free();
        let first = ports.open(shared(3000), Some(host)).unwrap();
        // Nobody has to choose, because it already is there.
        let second = ports.open(shared(3000), None).unwrap();
        let same = ports.open(shared(3000), Some(host)).unwrap();
        assert_eq!((second.host, same.host), (host, host));
        assert_eq!(list(&ports), [(3000, host)]);
        let error = ports
            .open(shared(4000), Some(host))
            .err()
            .unwrap()
            .to_string();
        assert!(error.ends_with("is in use on this computer"), "{error}");

        drop((first, same));
        let (mut client, _) = connect("127.0.0.1", host).unwrap();
        // Also with an open connection, closing takes no time.
        let start = Instant::now();
        drop(second);
        assert!(start.elapsed() < PATIENCE / 4);
        assert_eq!(list(&ports), []);
        // It must not look like a normal end.
        let error = client.read(&mut [0]).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::ConnectionReset);
        assert_eq!(ended.recv_timeout(PATIENCE), Ok(3000));
        assert!(connect("127.0.0.1", host).is_err());
        assert!(ports.open(shared(4000), Some(host)).is_ok());
    }

    #[test]
    fn closing_a_port_waits_once_for_connections_to_other_sessions() {
        let (ports, _ended) = ports();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let client = Arc::new(TcpStream::connect(listener.local_addr().unwrap()).unwrap());
        // It stays on its way, so this takes as long as possible.
        let _ticket = ports.0.waiting.enter(&client);
        let port = ports.open(shared(3000), Some(free())).unwrap();
        let start = Instant::now();
        drop(port);
        assert!(start.elapsed() >= MAX_HANDING_OVER);
        // At the end of the session, the port does not have to wait again.
        let port = ports.open(shared(3000), Some(free())).unwrap();
        ports.end();
        assert!(!port.stop());
    }

    #[test]
    fn a_port_that_is_not_in_the_list_is_free() {
        let (ports, _ended) = ports();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let client = Arc::new(TcpStream::connect(listener.local_addr().unwrap()).unwrap());
        // It stays on its way, so closing a port takes as long as possible.
        let _ticket = ports.0.waiting.enter(&client);
        let host = free();
        let open = || ports.open(shared(host), None).unwrap();
        let close = |port: Arc<Port>| {
            let weak = Arc::downgrade(&port);
            let thread = spawn(move || drop(port));
            while weak.strong_count() > 0 {
                sleep(Duration::from_millis(1));
            }
            thread
        };
        let first = close(open());
        assert_eq!(list(&ports), []);
        assert!(TcpStream::connect(("127.0.0.1", host)).is_err());
        first.join().unwrap();
        // Whoever wants it again at this moment does not get the next one.
        let second = close(open());
        assert_eq!(open().host, host);
        second.join().unwrap();
    }

    /// The program sends without an end.
    fn endless() -> Ports {
        let (tunnels, connect) = vm(
            FILES,
            |_, mut client: TcpStream| {
                while client.write_all(&[0; 16384]).is_ok() {}
            },
        );
        new(tunnels, connect)
    }

    /// macOS often loses a reset if the client is behind. This is a matter of chance.
    #[test]
    fn a_slow_client_sees_the_end() {
        let ports = endless();
        for round in 0..40 {
            let port = ports.open(shared(3000), Some(free())).unwrap();
            let (mut client, _) = connect("127.0.0.1", port.host).unwrap();
            let reader = spawn(move || {
                let mut buffer = vec![0; 1 << 20];
                loop {
                    match client.read(&mut buffer) {
                        Ok(0) => return None,
                        Ok(_) => sleep(Duration::from_millis(1)),
                        Err(error) => return Some(error.kind()),
                    }
                }
            });
            sleep(Duration::from_millis(20));
            // The end of 'forward', and that of the session
            if round % 2 == 0 {
                drop(port);
            } else {
                ports.end();
            }
            let end = reader.join().unwrap();
            assert_eq!(end, Some(io::ErrorKind::ConnectionReset));
        }
    }

    #[test]
    fn a_client_that_does_not_read_does_not_delay_the_end() {
        let ports = endless();
        let port = ports.open(shared(3000), Some(free())).unwrap();
        let _clients: Vec<_> = (0..20)
            .map(|_| connect("127.0.0.1", port.host).unwrap())
            .collect();
        sleep(Duration::from_millis(500));
        let start = Instant::now();
        ports.end();
        drop(port);
        assert!(start.elapsed() < Duration::from_secs(2));
    }

    #[test]
    fn a_vm_port_can_have_several_places() {
        let (ports, _ended) = ports();
        let hosts = [free(), free()];
        let open = hosts.map(|host| ports.open(shared(3000), Some(host)).unwrap());
        assert_eq!(list(&ports).len(), 2);
        for port in &open {
            assert_eq!(connect("127.0.0.1", port.host).unwrap().1, 3000);
        }
    }

    #[test]
    fn several_ports_open_at_once() {
        let (ports, _ended) = ports();
        let numbers = [free(), free()];
        let wanted = numbers.map(shared);
        let _taken = TcpListener::bind(("127.0.0.1", numbers[0])).unwrap();
        let open = ports.open_all(&wanted);
        let [Ok(first), Ok(second)] = &open[..] else {
            panic!("not possible");
        };
        assert!(first.host > numbers[0]);
        assert_eq!(second.host, numbers[1]);
        assert_eq!(connect("::1", first.host).unwrap().1, numbers[0]);
    }

    #[test]
    fn further_connections_wait_for_a_free_place() {
        let (ports, ended) = ports_with(FEW_FILES);
        for exclusive in [false, true] {
            let wanted = Wanted {
                vm: 3000,
                exclusive,
            };
            let port = ports.open(wanted, Some(free())).unwrap();
            let connect = || connect("127.0.0.1", port.host).unwrap();
            let mut all: Vec<_> = (0..FEW_CONNECTIONS).map(|_| connect()).collect();
            let mut waiting = TcpStream::connect(("127.0.0.1", port.host)).unwrap();
            waiting
                .set_read_timeout(Some(Duration::from_millis(200)))
                .unwrap();
            assert!(waiting.read(&mut [0; 2]).is_err());
            drop(all.pop());
            ended.recv_timeout(PATIENCE).unwrap();
            waiting.set_read_timeout(Some(PATIENCE)).unwrap();
            waiting.read_exact(&mut [0; 2]).unwrap();
            // The port can also be closed while all places are taken.
            let start = Instant::now();
            drop(port);
            assert!(start.elapsed() < PATIENCE / 4);
            drop((all, waiting));
            while ports.0.places.used() > 0 {
                assert!(start.elapsed() < PATIENCE);
                sleep(PAUSE);
            }
            while ended.try_recv().is_ok() {}
        }
    }

    #[test]
    fn a_panic_only_concerns_one_connection() {
        let calls = Mutex::new(0);
        let (tunnels, open) = vm(FILES, |port, mut client| {
            client.write_all(&port.to_be_bytes()).unwrap();
        });
        let ports = new(tunnels, move || {
            let mut calls = calls.lock().unwrap_or_else(PoisonError::into_inner);
            *calls += 1;
            assert_ne!(*calls, 1, "expected by this test");
            if *calls == 2 {
                return Err(io::ErrorKind::ConnectionRefused.into());
            }
            open()
        });
        let port = ports.open(shared(3000), Some(free())).unwrap();
        for works in [false, false, true] {
            let mut client = TcpStream::connect(("127.0.0.1", port.host)).unwrap();
            assert_eq!(client.read_to_end(&mut Vec::new()).is_ok(), works);
        }
    }

    #[test]
    fn a_connection_is_reset_if_nothing_listens() {
        let (ports, _ended) = ports();
        let port = ports.open(shared(81), Some(free())).unwrap();
        let start = Instant::now();
        for _ in 0..3 {
            let mut client = TcpStream::connect(("127.0.0.1", port.host)).unwrap();
            let error = client.read(&mut [0]).unwrap_err();
            assert_eq!(error.kind(), io::ErrorKind::ConnectionReset);
        }
        assert!(start.elapsed() < PATIENCE / 4);
    }

    #[test]
    fn a_port_can_be_closed_while_the_vm_does_not_answer() {
        let folder = tempfile::tempdir().unwrap();
        let tunnels = Tunnels::listen(&folder.path().join("s"), FILES).unwrap();
        // It says nothing, or that there is a tunnel, which is not true.
        for answer in [&[][..], &[1]] {
            let (sender, asked) = channel();
            let ports = new(tunnels.clone(), move || {
                let (host, mut vm) = UnixStream::pair()?;
                vm.write_all(answer)?;
                sender.send(vm).map_err(io::Error::other)?;
                Ok(host)
            });
            for ends_with_session in [false, true] {
                let port = ports.open(shared(3000), Some(free())).unwrap();
                let mut client = TcpStream::connect(("127.0.0.1", port.host)).unwrap();
                client.set_read_timeout(Some(PATIENCE)).unwrap();
                let mut vm = asked.recv_timeout(PATIENCE).unwrap();
                vm.read_exact(&mut [0; 18]).unwrap();
                let start = Instant::now();
                if ends_with_session {
                    ports.end();
                } else {
                    drop(port);
                }
                let error = client.read(&mut [0]).unwrap_err();
                assert_eq!(error.kind(), io::ErrorKind::ConnectionReset);
                assert!(start.elapsed() < Duration::from_secs(2));
            }
        }
    }

    #[test]
    fn fewer_files_allow_fewer_connections() {
        let folder = tempfile::tempdir().unwrap();
        for (files, expected) in [
            (0, 1),
            (FEW_FILES, FEW_CONNECTIONS),
            (FILES, 200),
            (FILES * 2, 200),
        ] {
            let socket = folder.path().join(files.to_string());
            let tunnels = Tunnels::listen(&socket, files).unwrap();
            assert_eq!(tunnels.max_connections, expected);
            assert!((1..=MAX_WAITING).contains(&tunnels.max_waiting));
        }
    }

    #[test]
    fn a_client_that_does_not_read_cannot_prevent_the_end() {
        let (tunnels, connect) = vm(
            FILES,
            |_, mut client| {
                while client.write_all(&[0; 10_000]).is_ok() {}
            },
        );
        let ports = new(tunnels, connect);
        let port = ports.open(shared(3000), Some(free())).unwrap();
        let mut client = TcpStream::connect(("127.0.0.1", port.host)).unwrap();
        client.set_read_timeout(Some(PATIENCE)).unwrap();
        client.read_exact(&mut [0]).unwrap();
        // Now it is stuck in both programs.
        sleep(Duration::from_millis(300));
        drop(port);
        let start = Instant::now();
        while ports.0.places.used() > 0 {
            assert!(start.elapsed() < PATIENCE / 4);
            sleep(Duration::from_millis(10));
        }
        assert!(io::copy(&mut client, &mut io::sink()).is_err());
    }
}

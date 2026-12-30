//! Ports of the host that lead to a VM. Only the host itself can reach them, unless the user wants something else.
//!
//! Each of them belongs to one session, and everything that arrives there is passed on unchanged.
//!
//! What arrives from the VM is not trusted. Every connection has threads of its own, so one that is slow, broken or
//! even panics does not affect the others.

mod address;
mod connections;
mod places;
mod tunnel;

use std::{
    io::{self, ErrorKind},
    net::{Ipv4Addr, TcpListener, TcpStream},
    os::{
        fd::{AsFd, BorrowedFd, OwnedFd},
        unix::net::UnixStream,
    },
    sync::{Arc, Mutex, MutexGuard, PoisonError, Weak},
    thread::{Builder, JoinHandle, sleep},
    time::{Duration, Instant},
};

use anyhow::{Context, Result, bail};
use hotdesk_chunks::{Reader, pass_on_until};
use rustix::{
    event::{PollFd, PollFlags, Timespec, poll},
    io::Errno,
};
use socket2::SockRef;
use tracing::{debug, info, trace};

pub use crate::{address::is_free, tunnel::Tunnels};
use crate::{
    address::{Place as Address, choose, choose_all, command, next_free, take},
    connections::{Connection, Connections, before_close, wait_until_closed},
    places::{Place, Places},
};

/// For all ports of a session together. Further connections wait until another has ended. This has nothing to do with the
/// connections that programs in the VM open, so a busy server does not take their places.
const MAX_CONNECTIONS: usize = 200;

/// Tunnels that have not shown yet what they belong to
const UNKNOWN_PER_CONNECTION: usize = 2;

/// Open files for one connection: the client and the tunnel, a copy of each, and the question to the VM
const FILES_PER_CONNECTION: usize = 5 + UNKNOWN_PER_CONNECTION;

/// How many files all connections of a session have open at most
pub const FILES: usize = MAX_CONNECTIONS * FILES_PER_CONNECTION;

/// After an error that probably comes from too many open files
const PAUSE: Duration = Duration::from_millis(50);

/// How long to wait before looking again whether there is a free place
const FULL_PAUSE: Duration = Duration::from_millis(2);

/// How long to wait for ports that are just being closed. Usually, this takes no time.
const MAX_CLOSING: Duration = Duration::from_secs(1);

const STACK: usize = 256 << 10;

/// Opens a new connection to `hotdesk-bridge` in the VM.
type Connect = dyn Fn() -> io::Result<UnixStream> + Send + Sync;

/// All ports of the host that lead to one VM
pub struct Ports {
    way: Arc<Way>,
    open: Mutex<Vec<Entry>>,
}

/// A port that is open, or was
struct Entry {
    port: Weak<Port>,
    /// Is there until the port of the host is free again, so a bit longer than the port.
    sockets: Weak<()>,
}

/// How connections get into the VM
struct Way {
    connect: Box<Connect>,
    tunnels: Tunnels,
    places: Arc<Places>,
}

/// A port of the VM that is available on the host. When the last copy is dropped, it is closed, and with it all of its
/// connections.
pub struct Port {
    pub vm: u16,
    pub host: u16,
    /// Everybody who can reach this address of the host can use it, too.
    pub address: Option<Ipv4Addr>,
    connections: Arc<Connections>,
    /// Accepts connections until the file is closed. Nothing if it was stopped.
    accepting: Mutex<Option<(OwnedFd, JoinHandle<()>)>>,
    /// Says that the sockets are closed. They are closed when this is dropped, which happens after [`Drop::drop`].
    _sockets: Arc<()>,
}

impl Ports {
    /// `connect` opens a new connection to `hotdesk-bridge` in the VM. It must not wait for long.
    pub fn new(
        tunnels: Tunnels,
        connect: impl Fn() -> io::Result<UnixStream> + Send + Sync + 'static,
    ) -> Self {
        Self {
            way: Arc::new(Way {
                places: Places::new(tunnels.max_connections),
                connect: Box::new(connect),
                tunnels,
            }),
            open: Mutex::default(),
        }
    }

    /// Makes a port available for this computer. Without a port of the host, it gets the one with the same number if
    /// possible, and otherwise another one. If it is already available there, or anywhere without such a wish, this only
    /// returns another copy.
    pub fn open(&self, vm: u16, host: Option<u16>) -> Result<Arc<Port>> {
        self.open_at(vm, host, None)
    }

    /// The same for everybody who can reach this address of the host. [`Ipv4Addr::UNSPECIFIED`] means all of its IPv4
    /// addresses.
    pub fn open_to_others(&self, vm: u16, host: u16, address: Ipv4Addr) -> Result<Arc<Port>> {
        self.open_at(vm, Some(host), Some(address))
    }

    fn open_at(&self, vm: u16, host: Option<u16>, address: Option<Ipv4Addr>) -> Result<Arc<Port>> {
        let (mut open, ports) = self.settled();
        let same = ports.iter().filter(|port| port.vm == vm);
        let same = same.filter(|port| host.is_none_or(|host| port.host == host));
        let found = same.clone().filter(|port| port.address == address);
        // The same number is best.
        if let Some(port) = found.min_by_key(|port| port.host != vm) {
            return Ok(Arc::clone(port));
        }
        // Everybody who asks gets what they have asked for, or nothing. Nobody would expect that somebody else opens or
        // closes it for the network.
        if let (Some(host), Some(port)) = (host, same.clone().next()) {
            let reach = match port.address {
                Some(address) => format!("under the address {address}"),
                None => "only for this computer".to_owned(),
            };
            let other = next_free(host).map(|other| {
                let command = command(other, vm, address);
                format!(". '{command}' chooses another one")
            });
            bail!(
                "port {host} of this computer already leads there, but {reach}{}",
                other.unwrap_or_default()
            );
        }
        drop(ports);
        let place = match host {
            Some(host) => take(host, vm, address)?,
            None => choose(vm)?,
        };
        self.serve(vm, place, &mut open)
    }

    /// The same for several ports without a wish for the host, in the same order. Each of them must be there only once.
    pub fn open_all(&self, ports: &[u16]) -> Vec<Result<Arc<Port>>> {
        let (mut open, _) = self.settled();
        let addresses = ports.iter().zip(choose_all(ports));
        addresses
            .map(|(vm, address)| self.serve(*vm, address?, &mut open))
            .collect()
    }

    /// Breaks off all connections, and waits a short time until the clients know it. Call this before the process ends.
    pub fn end(&self) {
        let ports = self.list();
        for port in &ports {
            port.stop();
        }
        let clients: Vec<_> = ports
            .iter()
            .flat_map(|port| port.connections.end())
            .collect();
        wait_until_closed(&clients);
    }

    /// Sorted by their number in the VM. The ports of the host that are not in it are free again.
    pub fn list(&self) -> Vec<Arc<Port>> {
        let (open, mut ports) = self.settled();
        drop(open);
        ports.sort_by_key(|port| (port.vm, port.host));
        ports
    }

    /// The list, and the ports in it that are open. Waits a short time if others are just being closed.
    fn settled(&self) -> (MutexGuard<'_, Vec<Entry>>, Vec<Arc<Port>>) {
        let start = Instant::now();
        loop {
            let open = self.open.lock().unwrap_or_else(PoisonError::into_inner);
            // In this order, because nobody can close them any more once we have them.
            let ports = open.iter().filter_map(Entry::port).collect();
            if start.elapsed() > MAX_CLOSING || !open.iter().any(Entry::is_closing) {
                return (open, ports);
            }
            drop(open);
            drop(ports);
            sleep(Duration::from_millis(1));
        }
    }

    fn serve(&self, vm: u16, address: Address, open: &mut Vec<Entry>) -> Result<Arc<Port>> {
        let (stop, stopped) = UnixStream::pair().context("cannot open a port")?;
        let connections = Arc::new(Connections::default());
        let (host, others) = (address.port, address.address);
        let (way, theirs) = (Arc::clone(&self.way), Arc::clone(&connections));
        let thread = Builder::new()
            .name("port".to_owned())
            .stack_size(STACK)
            .spawn(move || way.accept(vm, &address, &theirs, stopped.as_fd()))
            .context("cannot start a thread for a port")?;
        let sockets = Arc::new(());
        let port = Arc::new(Port {
            vm,
            host,
            address: others,
            connections,
            accepting: Mutex::new(Some((stop.into(), thread))),
            _sockets: Arc::clone(&sockets),
        });
        open.retain(|entry| entry.sockets.strong_count() > 0);
        open.push(Entry {
            port: Arc::downgrade(&port),
            sockets: Arc::downgrade(&sockets),
        });
        match others {
            None => info!("port {vm} of the VM is available as port {host}"),
            Some(address) => info!("port {vm} of the VM is available as {address}:{host}"),
        }
        Ok(port)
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

impl Port {
    /// Accepts no further connections. Afterwards, the port of the host is free, and all connections are known.
    fn stop(&self) {
        let mut accepting = self
            .accepting
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if let Some((stop, thread)) = accepting.take() {
            drop(stop);
            // It never waits for a connection, so this takes no time.
            let _ = thread.join();
        }
    }
}

impl Drop for Port {
    /// Must not need the list of ports, because whoever has locked it can be the one that drops this.
    fn drop(&mut self) {
        self.stop();
        self.connections.end();
    }
}

impl Way {
    /// Accepts connections until the other end of `stopped` is closed. Only starts a thread for each, because macOS refuses
    /// further ones as soon as 128 wait. As long as there is no place, they stay outside.
    fn accept(
        self: &Arc<Self>,
        vm: u16,
        address: &Address,
        connections: &Connections,
        stopped: BorrowedFd,
    ) {
        let mut is_full = false;
        loop {
            let listeners: &[TcpListener] = if is_full { &[] } else { &address.listeners };
            let mut files = vec![stopped];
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
                let Some(place) = self.places.take() else {
                    is_full = true;
                    break;
                };
                match listener.accept() {
                    Ok((client, _)) => {
                        // If this fails, or if there cannot be another thread, the connection is closed.
                        let _ = self.start(vm, client, connections, place);
                    }
                    // It is gone already.
                    Err(error) if error.kind() == ErrorKind::WouldBlock => {}
                    // Probably, there are too many open files.
                    Err(_) => sleep(PAUSE),
                }
            }
        }
    }

    fn start(
        self: &Arc<Self>,
        vm: u16,
        client: TcpStream,
        connections: &Connections,
        place: Place,
    ) -> io::Result<()> {
        // Until there is a way into the VM, the client sees a reset whenever this ends. An empty answer would look as if a
        // program had sent it.
        let _ = SockRef::from(&client).set_linger(Some(Duration::ZERO));
        // macOS copies this from the listener.
        client.set_nonblocking(false)?;
        let connection = connections.add(client);
        let this = Arc::clone(self);
        let handle = move || {
            let _place = place;
            // The client sees that it is closed.
            match this.pass_on(vm, &connection) {
                Ok(()) => trace!("a connection to port {vm} of the VM is over"),
                Err(error) => debug!("a connection to port {vm} of the VM has failed: {error}"),
            }
        };
        Builder::new().stack_size(STACK).spawn(handle).map(drop)
    }

    fn pass_on(&self, vm: u16, connection: &Connection) -> io::Result<()> {
        let tunnel = self.tunnels.open((self.connect)()?, vm)?;
        let Some(client) = connection.client() else {
            return Ok(());
        };
        let _ = SockRef::from(&*client).set_linger(None);
        let _ = pass_on_until(&client, &tunnel, Reader::of(&tunnel), &connection.breaker);
        before_close(&client);
        Ok(())
    }
}

/// Waits until one of these files has something to read or has ended, and says for each whether it does. Without a
/// `limit`, this can take forever.
fn wait(files: &[BorrowedFd], limit: Option<Duration>) -> io::Result<Vec<bool>> {
    let limit = limit.and_then(|limit| Timespec::try_from(limit).ok());
    let mut files: Vec<_> = files
        .iter()
        .map(|file| PollFd::from_borrowed_fd(*file, PollFlags::IN))
        .collect();
    loop {
        match poll(&mut files, limit.as_ref()) {
            Err(Errno::INTR) => {}
            result => {
                result?;
                return Ok(files.iter().map(|f| !f.revents().is_empty()).collect());
            }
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

    const PATIENCE: Duration = Duration::from_secs(20);

    /// For tests that take all places. All tests share one process, and each connection has five threads here, with those
    /// of the program and the VM. On a Mac with little memory, a process can only have 2048, so only few tests can use all
    /// [`FILES`].
    const FEW_FILES: usize = FILES / 10;

    /// The places with [`FEW_FILES`]
    const FEW_CONNECTIONS: usize = MAX_CONNECTIONS / 10;

    /// Pairs of the port in the VM and that on the host
    fn list(ports: &Ports) -> Vec<(u16, u16)> {
        let ports = ports.list();
        ports.iter().map(|port| (port.vm, port.host)).collect()
    }

    /// Opens connections to a VM that is not there. `serve` is a program that listens on every port, except for 81.
    fn vm(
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
        (Ports::new(tunnels, connect), ended)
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
        let port = ports.open(3000, Some(host)).unwrap();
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
        let first = ports.open(3000, Some(host)).unwrap();
        // Nobody has to choose, because it already is there.
        let second = ports.open(3000, None).unwrap();
        let same = ports.open(3000, Some(host)).unwrap();
        assert_eq!((second.host, same.host), (host, host));
        assert_eq!(list(&ports), [(3000, host)]);
        let error = ports.open(4000, Some(host)).err().unwrap().to_string();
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
        assert!(ports.open(4000, Some(host)).is_ok());
    }

    #[test]
    fn a_port_that_is_not_in_the_list_is_free() {
        let (ports, _ended) = ports();
        let host = free();
        for round in 0..80 {
            let port = ports.open(host, None).unwrap();
            assert_eq!(port.host, host, "{round}");
            let weak = Arc::downgrade(&port);
            let thread = spawn(move || drop(port));
            let start = Instant::now();
            // Exactly now, its sockets can still be open. In every fourth round, it can also still be there.
            while round % 4 != 3 && weak.strong_count() > 0 {
                assert!(start.elapsed() < PATIENCE);
                std::hint::spin_loop();
            }
            match round % 4 {
                0 => {
                    assert_eq!(list(&ports), []);
                    assert!(TcpStream::connect(("127.0.0.1", host)).is_err());
                }
                1 => drop(ports.open(host, Some(host)).unwrap()),
                _ => assert_eq!(ports.open(host, None).unwrap().host, host, "{round}"),
            }
            thread.join().unwrap();
        }
    }

    #[test]
    fn the_same_number_is_preferred() {
        let (ports, _ended) = ports();
        let number = free();
        let program = TcpListener::bind(("127.0.0.1", number)).unwrap();
        let other = ports.open(number, None).unwrap();
        assert_ne!(other.host, number);
        drop(program);
        // It keeps what it has, until somebody asks for the same number.
        assert_eq!(ports.open(number, None).unwrap().host, other.host);
        let _same = ports.open(number, Some(number)).unwrap();
        assert_eq!(ports.open(number, None).unwrap().host, number);
    }

    #[test]
    fn a_port_is_never_open_to_more_than_asked() {
        let (ports, _ended) = ports();
        let host = free();
        let wide = Ipv4Addr::UNSPECIFIED;
        let local = ports.open(host, Some(host)).unwrap();
        let refused = |result: Result<Arc<Port>>| result.err().unwrap().to_string();
        let error = refused(ports.open_to_others(host, host, wide));
        assert!(error.contains("only for this computer"), "{error}");
        assert!(error.contains("'hotdesk forward 0.0.0.0:"), "{error}");
        assert!(error.contains(&format!(":{host}' chooses")), "{error}");
        assert!(!error.contains(&format!(":{host}:")), "{error}");
        assert_eq!(local.address, None);
        drop(local);

        let open = if cfg!(target_os = "linux") {
            ports.open_to_others(host, host, wide).unwrap()
        } else {
            // It only claims to be open, because macOS could ask the user about it.
            let mut place = take(host, host, None).unwrap();
            place.address = Some(wide);
            let (mut open, _) = ports.settled();
            ports.serve(host, place, &mut open).unwrap()
        };
        assert_eq!(open.address, Some(wide));
        let copy = ports.open_to_others(host, host, wide).unwrap();
        assert!(Arc::ptr_eq(&open, &copy));
        let error = refused(ports.open(host, Some(host)));
        assert!(error.contains("under the address 0.0.0.0"), "{error}");
        refused(ports.open_to_others(host, host, Ipv4Addr::new(192, 0, 2, 1)));
        // Whoever has no wish gets one that is only for this computer.
        let other = ports.open(host, None).unwrap();
        assert_eq!(other.address, None);
        assert_ne!(other.host, host);
        for address in ["127.0.0.1", "::1"] {
            assert_eq!(connect(address, host).unwrap().1, host);
        }
        drop((open, copy));
        assert!(TcpStream::connect(("127.0.0.1", host)).is_err());
    }

    /// macOS could ask the user about this.
    #[cfg(target_os = "linux")]
    #[test]
    fn everything_arrives_under_the_other_address() {
        let (ports, _ended) = ports();
        let other = crate::address::tests::OTHER;
        for address in [Ipv4Addr::UNSPECIFIED, other] {
            let host = free();
            let _open = ports.open_to_others(3000, host, address).unwrap();
            for reached in ["127.0.0.2", "127.0.0.1", "::1"] {
                assert_eq!(connect(reached, host).unwrap().1, 3000);
            }
        }
    }

    /// The program sends without an end.
    fn endless() -> Ports {
        let (tunnels, connect) = vm(
            FILES,
            |_, mut client: TcpStream| {
                while client.write_all(&[0; 16384]).is_ok() {}
            },
        );
        Ports::new(tunnels, connect)
    }

    /// macOS often loses a reset if the client is behind. This is a matter of chance.
    #[test]
    fn a_slow_client_sees_the_end() {
        let ports = endless();
        let host = free();
        for round in 0..40 {
            let port = ports.open(3000, Some(host)).unwrap();
            let (mut client, _) = connect("127.0.0.1", port.host).unwrap();
            let reader = spawn(move || {
                let mut buffer = vec![0; 1 << 20];
                let start = Instant::now();
                loop {
                    assert!(start.elapsed() < PATIENCE);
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
        let port = ports.open(3000, Some(free())).unwrap();
        let _clients: Vec<_> = (0..20)
            .map(|_| connect("127.0.0.1", port.host).unwrap())
            .collect();
        sleep(Duration::from_millis(500));
        let start = Instant::now();
        ports.end();
        drop(port);
        assert!(start.elapsed() < PATIENCE / 4);
    }

    #[test]
    fn a_vm_port_can_have_several_places() {
        let (ports, _ended) = ports();
        let hosts = [free(), free()];
        let open = hosts.map(|host| ports.open(3000, Some(host)).unwrap());
        assert_eq!(list(&ports).len(), 2);
        for port in &open {
            assert_eq!(connect("127.0.0.1", port.host).unwrap().1, 3000);
        }
    }

    #[test]
    fn several_ports_open_at_once() {
        let (ports, _ended) = ports();
        let numbers = [free(), free()];
        let _taken = TcpListener::bind(("127.0.0.1", numbers[0])).unwrap();
        let open = ports.open_all(&numbers);
        let [Ok(first), Ok(second)] = &open[..] else {
            panic!("not possible");
        };
        assert!(!numbers.contains(&first.host));
        assert_eq!(second.host, numbers[1]);
        assert_eq!(connect("::1", first.host).unwrap().1, numbers[0]);
    }

    #[test]
    fn further_connections_wait_for_a_free_place() {
        let (ports, ended) = ports_with(FEW_FILES);
        let port = ports.open(3000, Some(free())).unwrap();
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
        while ports.way.places.used() > 0 {
            assert!(start.elapsed() < PATIENCE);
            sleep(PAUSE);
        }
    }

    #[test]
    fn a_panic_only_concerns_one_connection() {
        let calls = Mutex::new(0);
        let (tunnels, open) = vm(FILES, |port, mut client| {
            client.write_all(&port.to_be_bytes()).unwrap();
        });
        let ports = Ports::new(tunnels, move || {
            let mut calls = calls.lock().unwrap_or_else(PoisonError::into_inner);
            *calls += 1;
            assert_ne!(*calls, 1, "expected by this test");
            if *calls == 2 {
                return Err(io::ErrorKind::ConnectionRefused.into());
            }
            open()
        });
        let port = ports.open(3000, Some(free())).unwrap();
        for works in [false, false, true] {
            let mut client = TcpStream::connect(("127.0.0.1", port.host)).unwrap();
            assert_eq!(client.read_to_end(&mut Vec::new()).is_ok(), works);
        }
    }

    #[test]
    fn a_connection_is_reset_if_nothing_listens() {
        let (ports, _ended) = ports();
        let port = ports.open(81, Some(free())).unwrap();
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
        let host = free();
        // It says nothing, or that there is a tunnel, which is not true.
        for answer in [&[][..], &[1]] {
            let (sender, asked) = channel();
            let ports = Ports::new(tunnels.clone(), move || {
                let (host, mut vm) = UnixStream::pair()?;
                vm.write_all(answer)?;
                sender.send(vm).map_err(io::Error::other)?;
                Ok(host)
            });
            for ends_with_session in [false, true] {
                let port = ports.open(3000, Some(host)).unwrap();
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
                assert!(start.elapsed() < PATIENCE / 4);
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
        let ports = Ports::new(tunnels, connect);
        let port = ports.open(3000, Some(free())).unwrap();
        let mut client = TcpStream::connect(("127.0.0.1", port.host)).unwrap();
        client.set_read_timeout(Some(PATIENCE)).unwrap();
        client.read_exact(&mut [0]).unwrap();
        // Now it is stuck in both programs.
        sleep(Duration::from_millis(300));
        drop(port);
        let start = Instant::now();
        while ports.way.places.used() > 0 {
            assert!(start.elapsed() < PATIENCE / 4);
            sleep(Duration::from_millis(10));
        }
        assert!(io::copy(&mut client, &mut io::sink()).is_err());
    }
}

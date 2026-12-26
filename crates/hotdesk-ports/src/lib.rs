//! Ports of the host that lead to a VM. Only the host itself can reach them.
//!
//! What arrives from the VM is not trusted. Every connection has threads of its own, so one that is slow, broken or
//! even panics does not affect the others.

mod address;
mod connections;
mod tunnel;

use std::{
    io,
    net::{TcpListener, TcpStream},
    os::unix::net::UnixStream,
    sync::{Arc, Mutex, MutexGuard, PoisonError, Weak},
    thread::{Builder, JoinHandle, sleep},
    time::Duration,
};

use anyhow::{Context, Result};
use hotdesk_chunks::{Reader, pass_on_until};
use rustix::event::{PollFd, PollFlags, Timespec, poll};
use socket2::SockRef;

pub use crate::{address::preview, tunnel::Tunnels};
use crate::{
    address::{Place, take, take_all, take_next},
    connections::{Connections, before_close, wait_until_closed},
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

/// How long to wait before looking again whether there is a free place.
const PAUSE: Duration = Duration::from_millis(50);

const STACK: usize = 256 << 10;

/// Opens a new connection to `hotdesk-bridge` in the VM.
type Connect = dyn Fn() -> io::Result<UnixStream> + Send + Sync;

/// All ports of the host that lead to one VM
pub struct Ports {
    connect: Arc<Connect>,
    tunnels: Tunnels,
    open: Mutex<Vec<Weak<Port>>>,
    places: Arc<()>,
}

/// A port of the VM that is available on the host. When the last copy is dropped, it is closed, and with it all of its
/// connections.
pub struct Port {
    pub vm: u16,
    pub host: u16,
    connections: Arc<Connections>,
    /// Dropping it ends the thread.
    stop: Option<UnixStream>,
    thread: Option<JoinHandle<()>>,
}

impl Ports {
    /// `connect` opens a new connection to `hotdesk-bridge` in the VM. It must not wait for long.
    pub fn new(
        tunnels: Tunnels,
        connect: impl Fn() -> io::Result<UnixStream> + Send + Sync + 'static,
    ) -> Self {
        Self {
            connect: Arc::new(connect),
            tunnels,
            open: Mutex::default(),
            places: Arc::default(),
        }
    }

    /// Makes a port available. Without a port of the host, it gets the one with the same number, or the next free one.
    /// If it is already available there, this only returns another copy.
    pub fn open(&self, vm: u16, host: Option<u16>) -> Result<Arc<Port>> {
        let mut open = self.lock();
        let fits = |port: &Arc<Port>| port.vm == vm && host.is_none_or(|host| port.host == host);
        if let Some(port) = open.iter().filter_map(Weak::upgrade).find(fits) {
            return Ok(port);
        }
        let place = match host {
            Some(host) => take(host, vm)?,
            None => take_next(vm)?,
        };
        self.serve(vm, place, &mut open)
    }

    /// The same for several ports without a wish for the host, in the same order. Each of them must be there only once.
    pub fn open_all(&self, ports: &[u16]) -> Vec<Result<Arc<Port>>> {
        let mut open = self.lock();
        let places = ports.iter().zip(take_all(ports));
        places
            .map(|(vm, place)| self.serve(*vm, place?, &mut open))
            .collect()
    }

    /// Breaks off all connections, and waits a short time until the clients know it. Call this before the process ends.
    pub fn end(&self) {
        let ports: Vec<_> = self.lock().iter().filter_map(Weak::upgrade).collect();
        let clients: Vec<_> = ports
            .iter()
            .flat_map(|port| port.connections.end())
            .collect();
        wait_until_closed(&clients);
    }

    /// Pairs of the port in the VM and that on the host
    pub fn list(&self) -> Vec<(u16, u16)> {
        let ports: Vec<_> = self.lock().iter().filter_map(Weak::upgrade).collect();
        let mut ports: Vec<_> = ports.iter().map(|port| (port.vm, port.host)).collect();
        ports.sort_unstable();
        ports
    }

    fn lock(&self) -> MutexGuard<'_, Vec<Weak<Port>>> {
        self.open.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn serve(&self, vm: u16, place: Place, open: &mut Vec<Weak<Port>>) -> Result<Arc<Port>> {
        let (stop, stopped) = UnixStream::pair().context("cannot open a port")?;
        let connections = Arc::new(Connections::default());
        let host = place.port;
        let server = Server {
            vm,
            place,
            stopped,
            connect: Arc::clone(&self.connect),
            tunnels: self.tunnels.clone(),
            connections: Arc::clone(&connections),
            places: Arc::clone(&self.places),
        };
        let thread = Builder::new()
            .name("port".to_owned())
            .stack_size(STACK)
            .spawn(move || server.run())
            .context("cannot start a thread for a port")?;
        let port = Arc::new(Port {
            vm,
            host,
            connections,
            stop: Some(stop),
            thread: Some(thread),
        });
        open.retain(|port| port.strong_count() > 0);
        open.push(Arc::downgrade(&port));
        Ok(port)
    }
}

impl Drop for Port {
    fn drop(&mut self) {
        drop(self.stop.take());
        if let Some(thread) = self.thread.take() {
            // It never waits for a connection, so this takes no time.
            let _ = thread.join();
        }
        self.connections.end();
    }
}

/// Accepts connections to one port.
struct Server {
    vm: u16,
    place: Place,
    /// The other end is closed when it should stop.
    stopped: UnixStream,
    connect: Arc<Connect>,
    tunnels: Tunnels,
    connections: Arc<Connections>,
    /// Every connection holds a weak copy.
    places: Arc<()>,
}

impl Server {
    /// Only starts a thread for each connection, because macOS refuses further ones as soon as 128 wait.
    fn run(&self) {
        while let Some(ready) = self.wait() {
            for listener in ready {
                match listener.accept() {
                    Ok((client, _)) => self.start(client),
                    // It is gone already.
                    Err(error) if error.kind() == io::ErrorKind::WouldBlock => {}
                    // Probably, there are too many open files.
                    Err(_) => sleep(PAUSE),
                }
            }
        }
    }

    /// Returns those that somebody waits for, or nothing at the end.
    fn wait(&self) -> Option<Vec<&TcpListener>> {
        let is_full = Arc::weak_count(&self.places) >= self.tunnels.max_connections;
        let listeners = if is_full {
            &[]
        } else {
            &self.place.listeners[..]
        };
        let mut files = vec![PollFd::new(&self.stopped, PollFlags::IN)];
        files.extend(listeners.iter().map(|one| PollFd::new(one, PollFlags::IN)));
        let pause = Timespec::try_from(PAUSE).ok().filter(|_| is_full);
        if poll(&mut files, pause.as_ref()).is_err() {
            // A signal, or there is no memory
            sleep(PAUSE);
            return Some(Vec::new());
        }
        let mut ready = files.iter().map(|file| !file.revents().is_empty());
        if ready.next() == Some(true) {
            return None;
        }
        let ready = listeners.iter().zip(ready);
        Some(
            ready
                .filter_map(|(one, ready)| ready.then_some(one))
                .collect(),
        )
    }

    fn start(&self, client: TcpStream) {
        let vm = self.vm;
        let place = Arc::downgrade(&self.places);
        let connect = Arc::clone(&self.connect);
        let tunnels = self.tunnels.clone();
        let connections = Arc::clone(&self.connections);
        // If there cannot be another thread, this closes the connection.
        let _ = Builder::new().stack_size(STACK).spawn(move || {
            let _place = place;
            // macOS copies this from the listener.
            if client.set_nonblocking(false).is_err() {
                return;
            }
            // Until there is a way into the VM, the client sees a reset whenever this ends, also if the port is closed in
            // the meantime. An empty answer would look as if a program had sent it.
            let _ = SockRef::from(&client).set_linger(Some(Duration::ZERO));
            let Some(connection) = connections.add(client) else {
                return;
            };
            if let Ok(tunnel) = connect().and_then(|bridge| tunnels.open(bridge, vm))
                && let Some(client) = connection.client()
            {
                let _ = SockRef::from(&*client).set_linger(None);
                let _ = pass_on_until(&client, &tunnel, Reader::new(&tunnel), &connection.breaker);
                before_close(&client);
            }
        });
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
        time::Instant,
    };

    const PATIENCE: Duration = Duration::from_secs(20);

    /// Opens connections to a VM that is not there. `serve` is a program that listens on every port, except for 81.
    fn vm(
        serve: impl Fn(u16, TcpStream) + Send + Sync + 'static,
    ) -> (
        Tunnels,
        impl Fn() -> io::Result<UnixStream> + Send + Sync + 'static,
    ) {
        let folder = tempfile::tempdir().unwrap();
        let socket = folder.path().join("s");
        let tunnels = Tunnels::listen(&socket, FILES).unwrap();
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
                pass_on(&bridge, &tunnel, Reader::new(&tunnel))
            });
            Ok(host)
        };
        (tunnels, connect)
    }

    /// The program answers with the number of the port, and then sends everything back. Says when a connection has
    /// ended.
    fn ports() -> (Ports, Receiver<u16>) {
        let (sender, ended) = channel();
        let (tunnels, connect) = vm(move |port, mut client: TcpStream| {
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
        assert_eq!(ports.list(), [(3000, host)]);
        let error = ports.open(4000, Some(host)).err().unwrap().to_string();
        assert!(error.ends_with("is in use on this computer"), "{error}");

        drop((first, same));
        let (mut client, _) = connect("127.0.0.1", host).unwrap();
        // Also with an open connection, closing takes no time.
        let start = Instant::now();
        drop(second);
        assert!(start.elapsed() < PATIENCE / 4);
        assert_eq!(ports.list(), []);
        // It must not look like a normal end.
        let error = client.read(&mut [0]).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::ConnectionReset);
        assert_eq!(ended.recv_timeout(PATIENCE), Ok(3000));
        assert!(connect("127.0.0.1", host).is_err());
        assert!(ports.open(4000, Some(host)).is_ok());
    }

    /// The program sends without an end.
    fn endless() -> Ports {
        let (tunnels, connect) = vm(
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
        for round in 0..40 {
            let port = ports.open(3000, Some(free())).unwrap();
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
        let port = ports.open(3000, Some(free())).unwrap();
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
        let open = hosts.map(|host| ports.open(3000, Some(host)).unwrap());
        assert_eq!(ports.list().len(), 2);
        for port in &open {
            assert_eq!(connect("127.0.0.1", port.host).unwrap().1, 3000);
        }
    }

    #[test]
    fn several_ports_open_at_once() {
        let (ports, _ended) = ports();
        let wanted = [free(), free()];
        let _taken = TcpListener::bind(("127.0.0.1", wanted[0])).unwrap();
        let open = ports.open_all(&wanted);
        let [Ok(first), Ok(second)] = &open[..] else {
            panic!("not possible");
        };
        assert!(first.host > wanted[0]);
        assert_eq!(second.host, wanted[1]);
        assert_eq!(connect("::1", first.host).unwrap().1, wanted[0]);
    }

    #[test]
    fn further_connections_wait_for_a_free_place() {
        let (ports, ended) = ports();
        let port = ports.open(3000, Some(free())).unwrap();
        let connect = || connect("127.0.0.1", port.host).unwrap();
        let mut all: Vec<_> = (0..MAX_CONNECTIONS).map(|_| connect()).collect();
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
    }

    #[test]
    fn a_panic_only_concerns_one_connection() {
        let calls = Mutex::new(0);
        let (tunnels, open) = vm(|port, mut client| client.write_all(&port.to_be_bytes()).unwrap());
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
                let port = ports.open(3000, Some(free())).unwrap();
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
        for (files, expected) in [(0, 1), (FILES / 10, 20), (FILES, 200), (FILES * 2, 200)] {
            let socket = folder.path().join(files.to_string());
            let tunnels = Tunnels::listen(&socket, files).unwrap();
            assert_eq!(tunnels.max_connections, expected);
        }
    }

    #[test]
    fn a_client_that_does_not_read_cannot_prevent_the_end() {
        let (tunnels, connect) = vm(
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
        while Arc::weak_count(&ports.places) > 0 {
            assert!(start.elapsed() < PATIENCE / 4);
            sleep(Duration::from_millis(10));
        }
        assert!(io::copy(&mut client, &mut io::sink()).is_err());
    }
}

//! Gives a VM TCP connections to everything that the host can reach.
//!
//! The VM asks for them in the form of HTTP CONNECT or SOCKS5, on one Unix socket. Everything there is in
//! chunks, see [`hotdesk_chunks`]. There is nothing else than connections: no files, no Unix sockets, and no plain
//! HTTP requests on behalf of the VM. Nothing is filtered, unless the VM has a task for which it only needs a few
//! servers, see [`Reach`].
//!
//! What arrives is not trusted. Every connection has threads of its own, so one that is slow, broken
//! or even panics does not affect the others. There is a limit for their number, and further ones
//! wait until another has ended.
//!
//! A connection that breaks is reset on the other side, too. There is one known gap: on macOS, a program that leaves
//! megabytes of an answer unread while it sends does not learn of the reset before it reads them or closes the connection.

mod check;
mod connect;
mod request;

use std::{
    io::{self, BufRead, ErrorKind, Write},
    net::TcpStream,
    os::unix::net::{UnixListener, UnixStream},
    path::Path,
    sync::{Arc, mpsc::channel},
    thread::{Builder, sleep},
    time::Duration,
};

use anyhow::{Context, Result};
use hotdesk_chunks::{Place, Places, Reader, Writer, pass_on, refuse};

use tracing::{debug, trace};

pub use crate::check::{Unreachable, check};

/// Far more than programs usually need.
const MAX_CONNECTIONS: usize = 1000;

/// Open files that one connection can need, while it tries several addresses.
const FILES_PER_CONNECTION: usize = 2 + connect::MAX_ADDRESSES;

/// How many files the proxy has open at most
pub const FILES: usize = MAX_CONNECTIONS * FILES_PER_CONNECTION;

/// Enough for looking up a name, which needs the most. Buffers are not on the stack.
const STACK: usize = 256 << 10;

/// How long a client may take to say what it wants.
const TIMEOUT: Duration = Duration::from_secs(60);

/// Where a VM can connect to
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Reach {
    /// Everything that the host can reach
    Everything,
    /// Only these names or addresses, each with a port. The VM has to ask for exactly the same.
    Only(Vec<(String, u16)>),
}

impl Reach {
    fn contains(&self, host: &str, port: u16) -> bool {
        match self {
            Self::Everything => true,
            Self::Only(servers) => servers
                .iter()
                .any(|(name, only)| name == host && *only == port),
        }
    }
}

/// Accepts connections on a new Unix socket, in threads of its own, until this process ends. Whoever
/// can open the socket can use the proxy.
///
/// With fewer `files` than [`FILES`], there can be fewer connections at once.
pub fn start(socket: &Path, files: usize, reach: Reach) -> Result<()> {
    let max_connections = (files / FILES_PER_CONNECTION).clamp(1, MAX_CONNECTIONS);
    let listener = UnixListener::bind(socket)
        .with_context(|| format!("cannot create the socket {}", socket.display()))?;
    serve(listener, max_connections, Arc::new(reach))
        .context("cannot start a thread for the network")
}

/// Accepts connections in a thread that does nothing else. macOS refuses further ones as soon as 128 wait,
/// and it can take a while to start a thread for each when a program opens hundreds at once.
fn serve(listener: UnixListener, max_connections: usize, reach: Arc<Reach>) -> io::Result<()> {
    let places = Places::new(max_connections);
    let (accepted, clients) = channel();
    Builder::new().name("proxy".to_owned()).spawn(move || {
        for (place, client) in clients {
            let reach = Arc::clone(&reach);
            // If there cannot be another thread, this closes the connection.
            let _ = Builder::new().stack_size(STACK).spawn(move || {
                let _place: Place = place;
                // The other side already knows, or is gone.
                let _ = handle(&client, &reach);
            });
        }
    })?;
    Builder::new().name("accept".to_owned()).spawn(move || {
        loop {
            let place = places.take();
            match listener.accept() {
                Ok((client, _)) => {
                    // The other thread never ends before this one.
                    let _ = accepted.send((place, client));
                }
                // Probably, there are too many open files in the whole system.
                Err(_) => sleep(Duration::from_millis(100)),
            }
        }
    })?;
    Ok(())
}

fn handle(client: &UnixStream, reach: &Reach) -> io::Result<()> {
    client.set_read_timeout(Some(TIMEOUT))?;
    let mut input = Reader::of(client);
    match open(&mut input, &mut Writer::new(client), reach) {
        // Some do not wait for the answer, so the buffer may already have more.
        Ok(server) => pass_on(&server, client, input),
        Err(_) => refuse(client, input),
    }
}

/// Connects to what the client asks for. If this fails, the client knows why.
fn open(input: &mut impl BufRead, output: &mut impl Write, reach: &Reach) -> io::Result<TcpStream> {
    let request = request::read(input, output)?;
    let (host, port) = (&request.host, request.port);
    let server = if reach.contains(&request.host, request.port) {
        connect::connect(&request.host, request.port)
    } else {
        let reason = "this VM may not connect to it";
        Err(io::Error::new(ErrorKind::PermissionDenied, reason))
    };
    match server {
        Ok(server) => {
            trace!("connected to {host}:{port}");
            request.accept(output)?;
            Ok(server)
        }
        Err(error) => {
            debug!("no connection to {host}:{port}: {error}");
            request.refuse(output, &error)?;
            Err(error)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        io::Read,
        net::{Shutdown, SocketAddr, TcpListener},
        thread,
    };

    /// A proxy, and a server that is about to accept a connection.
    struct Network {
        folder: tempfile::TempDir,
        /// The program in the VM that passes on connections to the proxy
        bridge: SocketAddr,
        server: TcpListener,
    }

    impl Network {
        fn new() -> Self {
            Self::with(FILES, Reach::Everything)
        }

        fn with(files: usize, reach: Reach) -> Self {
            let folder = tempfile::tempdir().unwrap();
            let socket = folder.path().join("sock");
            start(&socket, files, reach).unwrap();
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let bridge = listener.local_addr().unwrap();
            thread::spawn(move || {
                hotdesk_bridge::serve(&listener, || UnixStream::connect(&socket));
            });
            Self {
                folder,
                bridge,
                server: TcpListener::bind("127.0.0.1:0").unwrap(),
            }
        }

        fn port(&self) -> u16 {
            self.server.local_addr().unwrap().port()
        }

        /// Without the bridge
        fn client(&self) -> UnixStream {
            loop {
                match UnixStream::connect(self.folder.path().join("sock")) {
                    // Too many at once, until the proxy has accepted some.
                    Err(error) if error.kind() == ErrorKind::ConnectionRefused => {
                        sleep(Duration::from_millis(1));
                    }
                    result => return result.unwrap(),
                }
            }
        }

        /// Sends a request, and returns the connection after an answer of this length.
        fn ask(&self, request: &[u8], answer: usize) -> (TcpStream, Vec<u8>) {
            let mut client = TcpStream::connect(self.bridge).unwrap();
            client.write_all(request).unwrap();
            let mut received = vec![0; answer];
            client.read_exact(&mut received).unwrap();
            (client, received)
        }

        fn connect(&self) -> (TcpStream, TcpStream) {
            let request = format!("CONNECT 127.0.0.1:{} HTTP/1.1\r\n\r\n", self.port());
            let (client, answer) = self.ask(request.as_bytes(), CONNECTED.len());
            assert_eq!(answer, CONNECTED);
            (client, self.server.accept().unwrap().0)
        }

        /// The whole answer to a request that is refused.
        fn refused(&self, request: &[u8]) -> Vec<u8> {
            let client = self.ask(request, 0).0;
            // The end is there before the answer. It must not get in its way.
            client.shutdown(Shutdown::Write).unwrap();
            sleep(Duration::from_millis(50));
            read_all(&client)
        }
    }

    const CONNECTED: &[u8] = b"HTTP/1.1 200 Connection established\r\n\r\n";

    fn socks(kind: u8, address: &[u8], port: u16) -> Vec<u8> {
        [&[5, 1, 0, 5, 1, 0, kind], address, &port.to_be_bytes()].concat()
    }

    fn read_all(mut stream: impl Read) -> Vec<u8> {
        let mut data = Vec::new();
        stream.read_to_end(&mut data).unwrap();
        data
    }

    #[test]
    fn each_direction_ends_on_its_own() {
        let network = Network::new();
        for is_reversed in [false, true] {
            let (client, server) = network.connect();
            let (mut from, mut to) = if is_reversed {
                (server, client)
            } else {
                (client, server)
            };
            let data = vec![7; 5_000_000];
            thread::scope(|scope| {
                scope.spawn(|| {
                    (&from).write_all(&data).unwrap();
                    from.shutdown(Shutdown::Write).unwrap();
                });
                // Without printing megabytes
                assert!(read_all(&to).iter().eq(&data));
            });
            to.write_all(b"answer").unwrap();
            drop(to);
            let mut answer = String::new();
            from.read_to_string(&mut answer).unwrap();
            assert_eq!(answer, "answer");
        }
    }

    #[test]
    fn socks_accepts_names_and_addresses() {
        let network = Network::new();
        let port = network.port();
        let name = [&[9], b"localhost".as_slice()].concat();
        for request in [socks(1, &[127, 0, 0, 1], port), socks(3, &name, port)] {
            // Without waiting for the answers
            let request = [request.as_slice(), b"early"].concat();
            let (client, answer) = network.ask(&request, 12);
            assert_eq!(answer, [5, 0, 5, 0, 0, 1, 0, 0, 0, 0, 0, 0]);
            drop(client);
            assert_eq!(read_all(network.server.accept().unwrap().0), b"early");
        }
    }

    #[test]
    fn errors_are_passed_on() {
        let network = Network::new();
        // Nobody listens there any more.
        let port = TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let answer = network.refused(&socks(1, &[127, 0, 0, 1], port));
        assert_eq!(answer, [5, 0, 5, 5, 0, 1, 0, 0, 0, 0, 0, 0]);

        let request = format!("CONNECT 127.0.0.1:{port} HTTP/1.1\r\n\r\n");
        let answer = String::from_utf8(network.refused(request.as_bytes())).unwrap();
        assert!(answer.starts_with("HTTP/1.1 502 "), "{answer}");
        assert!(answer.contains("refused"), "{answer}");
    }

    #[test]
    fn a_vm_with_a_task_only_reaches_what_it_needs() {
        let allowed = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = allowed.local_addr().unwrap().port();
        let network = Network::with(FILES, Reach::Only(vec![("127.0.0.1".to_owned(), port)]));
        let answer = network.ask(&socks(1, &[127, 0, 0, 1], port), 12).1;
        assert_eq!(answer.get(3), Some(&0));
        // Another port, and another name for the same computer
        let name = [&[9], b"localhost".as_slice()].concat();
        for request in [
            socks(1, &[127, 0, 0, 1], network.port()),
            socks(3, &name, port),
        ] {
            assert_eq!(network.refused(&request).get(3), Some(&1));
        }
        let request = format!("CONNECT 127.0.0.1:{} HTTP/1.1\r\n\r\n", network.port());
        let answer = String::from_utf8(network.refused(request.as_bytes())).unwrap();
        assert!(answer.contains("may not connect"), "{answer}");
    }

    #[test]
    fn nonsense_does_no_harm() {
        let network = Network::new();
        let long = vec![b'a'; 100_000];
        for request in [
            &b"\r\n\r\n"[..],
            b"\0\0\0\0\n\n",
            &[0xff; 50],
            &[5],
            &[5, 255],
            &long,
        ] {
            let mut client = TcpStream::connect(network.bridge).unwrap();
            // It may be closed before everything is sent.
            let _ = client.write_all(request);
            let _ = client.shutdown(Shutdown::Write);
            let _ = client.read_to_end(&mut Vec::new());

            // Not in chunks
            let mut client = network.client();
            let _ = client.write_all(request);
            let _ = client.shutdown(Shutdown::Write);
            let _ = client.read_to_end(&mut Vec::new());
        }
        network.connect();
    }

    #[test]
    fn fewer_files_allow_fewer_connections() {
        let network = Network::with(3 * FILES_PER_CONNECTION, Reach::Everything);
        let mut open: Vec<_> = (0..3).map(|_| network.connect()).collect();
        let request = format!("CONNECT 127.0.0.1:{} HTTP/1.1\r\n\r\n", network.port());
        let mut waiting = network.ask(request.as_bytes(), 0).0;
        waiting
            .set_read_timeout(Some(Duration::from_millis(200)))
            .unwrap();
        assert!(waiting.read(&mut [0]).is_err());
        open.pop();
        waiting
            .set_read_timeout(Some(Duration::from_secs(20)))
            .unwrap();
        waiting.read_exact(&mut [0]).unwrap();
    }

    #[test]
    fn hundreds_of_idle_connections_do_not_get_in_the_way() {
        let network = Network::new();
        let _idle: Vec<_> = (0..300).map(|_| network.client()).collect();
        network.connect();
    }
}

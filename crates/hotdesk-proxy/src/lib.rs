//! Gives a VM TCP connections to everything that the host can reach.
//!
//! The VM asks for them in the form of HTTP CONNECT or SOCKS5, on one Unix socket, and sends everything
//! in chunks, see [`hotdesk_chunks`]. Nothing is filtered, but there is also nothing else than
//! connections: no files, no Unix sockets, and no plain HTTP requests on behalf of the VM.
//!
//! What arrives is not trusted. Every connection has threads of its own, so one that is slow, broken
//! or even panics does not affect the others. There is a limit for their number, and further ones
//! wait until another has ended.

mod check;
mod connect;
mod relay;
mod request;

use std::{
    io::{self, BufRead, BufReader},
    net::TcpStream,
    os::unix::net::{UnixListener, UnixStream},
    path::Path,
    sync::{Arc, Condvar, Mutex, PoisonError, mpsc::channel},
    thread::{Builder, sleep},
    time::Duration,
};

use anyhow::{Context, Result};
use hotdesk_chunks::Reader;
use rustix::process::{Resource, Rlimit, getrlimit, setrlimit};

pub use crate::check::{Unreachable, check};

/// Far more than programs usually need.
const MAX_CONNECTIONS: usize = 1000;

/// Open files that one connection can need, while it tries several addresses.
const FILES_PER_CONNECTION: usize = 2 + connect::MAX_ADDRESSES;

/// Open files that are left for the rest of hotdesk.
const OTHER_FILES: usize = 200;

/// Enough for looking up a name, which needs the most. Buffers are not on the stack.
const STACK: usize = 256 << 10;

/// Accepts connections on a new Unix socket, in threads of its own, until this process ends. Whoever
/// can open the socket can use the proxy.
///
/// Raises the number of files that this process may open, if necessary.
pub fn start(socket: &Path) -> Result<()> {
    let listener = UnixListener::bind(socket)
        .with_context(|| format!("cannot create the socket {}", socket.display()))?;
    serve(listener, max_connections()).context("cannot start a thread for the network")
}

/// As many as the limit for open files allows.
fn max_connections() -> usize {
    let wanted = (MAX_CONNECTIONS * FILES_PER_CONNECTION + OTHER_FILES) as u64;
    let limit = getrlimit(Resource::Nofile);
    // Without a value, there is no limit.
    let mut files = limit.current.unwrap_or(wanted);
    if files < wanted {
        let raised = limit.maximum.unwrap_or(wanted).min(wanted);
        let new = Rlimit {
            current: Some(raised),
            maximum: limit.maximum,
        };
        if setrlimit(Resource::Nofile, new).is_ok() {
            files = raised;
        }
    }
    let files = usize::try_from(files).unwrap_or(usize::MAX);
    (files.saturating_sub(OTHER_FILES) / FILES_PER_CONNECTION).clamp(1, MAX_CONNECTIONS)
}

/// Accepts connections in a thread that does nothing else. macOS refuses further ones as soon as 128 wait,
/// and it can take a while to start a thread for each when a program opens hundreds at once.
fn serve(listener: UnixListener, max_connections: usize) -> io::Result<()> {
    let slots = Arc::new(Slots::new(max_connections));
    let (accepted, clients) = channel();
    Builder::new().name("proxy".to_owned()).spawn(move || {
        for (slot, client) in clients {
            // If there cannot be another thread, this closes the connection.
            let _ = Builder::new().stack_size(STACK).spawn(move || {
                let _slot: Slot = slot;
                // The other side already knows, or is gone.
                let _ = handle(&client);
            });
        }
    })?;
    Builder::new().name("accept".to_owned()).spawn(move || {
        loop {
            let slot = Slots::take(&slots);
            match listener.accept() {
                Ok((client, _)) => {
                    // The other thread never ends before this one.
                    let _ = accepted.send((slot, client));
                }
                // Probably, there are too many open files in the whole system.
                Err(_) => sleep(Duration::from_millis(100)),
            }
        }
    })?;
    Ok(())
}

fn handle(client: &UnixStream) -> io::Result<()> {
    client.set_read_timeout(Some(relay::TICK))?;
    let mut input = BufReader::new(Reader::new(client));
    match open(client, &mut input) {
        // Some do not wait for the answer, so the buffer may already have more.
        Ok(server) => relay::relay(client, input, &server),
        Err(_) => relay::finish(client, input),
    }
}

/// Connects to what the client asks for. If this fails, the client knows why.
fn open(mut client: &UnixStream, input: &mut impl BufRead) -> io::Result<TcpStream> {
    let request = request::read(input, &mut client)?;
    match connect::connect(&request.host, request.port) {
        Ok(server) => {
            request.accept(&mut client)?;
            Ok(server)
        }
        Err(error) => {
            request.refuse(&mut client, &error)?;
            Err(error)
        }
    }
}

/// Limits how many connections there are at once.
struct Slots {
    free: Mutex<usize>,
    changed: Condvar,
}

/// Gives its place back when it is dropped, also after a panic.
struct Slot(Arc<Slots>);

impl Slots {
    fn new(number: usize) -> Self {
        Self {
            free: Mutex::new(number),
            changed: Condvar::new(),
        }
    }

    /// Waits for a free one.
    fn take(slots: &Arc<Self>) -> Slot {
        let free = slots.free.lock().unwrap_or_else(PoisonError::into_inner);
        let mut free = slots
            .changed
            .wait_while(free, |free| *free == 0)
            .unwrap_or_else(PoisonError::into_inner);
        *free -= 1;
        Slot(Arc::clone(slots))
    }
}

impl Drop for Slot {
    fn drop(&mut self) {
        let mut free = self.0.free.lock().unwrap_or_else(PoisonError::into_inner);
        *free += 1;
        self.0.changed.notify_one();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hotdesk_chunks::Writer;
    use std::{
        io::{ErrorKind, Read, Write},
        net::{Shutdown, TcpListener},
        thread,
    };

    /// A program in the VM. What it sends arrives in chunks.
    struct Client(UnixStream);

    impl Client {
        /// The connection itself stays open, as in a VM on macOS.
        fn finish(&self) {
            Writer::new(&self.0).finish().unwrap();
        }
    }

    impl Write for &Client {
        fn write(&mut self, data: &[u8]) -> io::Result<usize> {
            Writer::new(&self.0).write(data)
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    impl Read for &Client {
        fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
            (&self.0).read(buffer)
        }
    }

    /// A proxy, and a server that is about to accept a connection.
    struct Network {
        folder: tempfile::TempDir,
        server: TcpListener,
    }

    impl Network {
        fn new() -> Self {
            let folder = tempfile::tempdir().unwrap();
            start(&folder.path().join("sock")).unwrap();
            Self {
                folder,
                server: TcpListener::bind("127.0.0.1:0").unwrap(),
            }
        }

        fn port(&self) -> u16 {
            self.server.local_addr().unwrap().port()
        }

        fn client(&self) -> Client {
            loop {
                match UnixStream::connect(self.folder.path().join("sock")) {
                    // Too many at once, until the proxy has accepted some.
                    Err(error) if error.kind() == ErrorKind::ConnectionRefused => {
                        sleep(Duration::from_millis(1));
                    }
                    result => return Client(result.unwrap()),
                }
            }
        }

        /// Sends a request, and returns the connection after an answer of this length.
        fn ask(&self, request: &[u8], answer: usize) -> (Client, Vec<u8>) {
            let client = self.client();
            (&client).write_all(request).unwrap();
            let mut received = vec![0; answer];
            (&client).read_exact(&mut received).unwrap();
            (client, received)
        }

        fn connect(&self) -> (Client, TcpStream) {
            let request = format!("CONNECT 127.0.0.1:{} HTTP/1.1\r\n\r\n", self.port());
            let (client, answer) = self.ask(request.as_bytes(), CONNECTED.len());
            assert_eq!(answer, CONNECTED);
            (client, self.server.accept().unwrap().0)
        }

        /// The whole answer to a request that is refused.
        fn refused(&self, request: &[u8]) -> Vec<u8> {
            let client = self.client();
            // At once, so that the end is there before the answer. It must not get in its way.
            let mut data = Vec::new();
            let mut writer = Writer::new(&mut data);
            writer.write_all(request).unwrap();
            writer.finish().unwrap();
            (&client.0).write_all(&data).unwrap();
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

    /// Sends a lot in one direction and ends it. Then the other one still has to work.
    fn check_half_close<A, B>(from: &A, to: &B, end: impl Fn())
    where
        for<'a> &'a A: Read + Write,
        for<'a> &'a B: Read + Write,
        A: Sync,
    {
        let data = vec![7; 5_000_000];
        thread::scope(|scope| {
            let sender = scope.spawn(|| {
                let mut from = from;
                from.write_all(&data)
            });
            let mut received = vec![0; data.len()];
            let mut to = to;
            to.read_exact(&mut received).unwrap();
            sender.join().unwrap().unwrap();
            // Without printing megabytes
            assert!(received.iter().all(|byte| *byte == 7));
            end();
            assert_eq!(read_all(to), b"");
            to.write_all(b"answer").unwrap();
            let mut answer = [0; 6];
            let mut from = from;
            from.read_exact(&mut answer).unwrap();
            assert_eq!(&answer, b"answer");
        });
    }

    #[test]
    fn each_direction_ends_on_its_own() {
        let network = Network::new();
        let (client, server) = network.connect();
        check_half_close(&client, &server, || {
            client.finish();
        });
        drop(server);
        assert_eq!(read_all(&client), b"");

        let (client, server) = network.connect();
        check_half_close(&server, &client, || {
            server.shutdown(Shutdown::Write).unwrap();
        });
        drop(client);
        assert_eq!(read_all(&server), b"");
    }

    /// With the program that runs in the VM in between
    #[test]
    fn it_works_through_the_bridge() {
        let network = Network::new();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let bridge = listener.local_addr().unwrap();
        let socket = network.folder.path().join("sock");
        thread::spawn(move || hotdesk_bridge::serve(&listener, || UnixStream::connect(&socket)));
        let connect = || {
            let mut client = TcpStream::connect(bridge).unwrap();
            client
                .write_all(&socks(1, &[127, 0, 0, 1], network.port()))
                .unwrap();
            client.read_exact(&mut [0; 12]).unwrap();
            (client, network.server.accept().unwrap().0)
        };

        let (client, server) = connect();
        check_half_close(&client, &server, || {
            client.shutdown(Shutdown::Write).unwrap();
        });
        drop(server);
        assert_eq!(read_all(&client), b"");

        let (client, server) = connect();
        check_half_close(&server, &client, || {
            server.shutdown(Shutdown::Write).unwrap();
        });
        drop(client);
        assert_eq!(read_all(&server), b"");
    }

    #[test]
    fn a_closed_client_ends_the_connection_to_the_server() {
        let network = Network::new();
        let (client, mut server) = network.connect();
        drop(client);
        assert_eq!(server.read(&mut [0]).unwrap(), 0);
        // The proxy notices at the latest when it cannot pass something on.
        server
            .set_read_timeout(Some(Duration::from_secs(10)))
            .unwrap();
        let error = loop {
            if let Err(error) = server.write_all(&[0; 1000]) {
                break error;
            }
            sleep(Duration::from_millis(1));
        };
        assert_ne!(error.kind(), ErrorKind::WouldBlock);
    }

    /// A server that does not read everything answers with this, and closes the connection.
    fn answer_early(mut server: TcpStream) {
        server.read_exact(&mut [0; 1000]).unwrap();
        server.write_all(&vec![7; 50_000]).unwrap();
    }

    #[test]
    fn an_early_answer_arrives_although_the_client_still_sends() {
        let network = Network::new();
        let (client, server) = network.connect();
        thread::scope(|scope| {
            scope.spawn(|| answer_early(server));
            // More than fits into any buffer, before it reads
            let mut sender = &client;
            sender.write_all(&vec![1; 20_000_000]).unwrap();
            sleep(Duration::from_millis(300));
            assert_eq!(read_all(&client).len(), 50_000);
        });
    }

    #[test]
    fn a_client_that_only_sends_learns_that_the_server_is_gone() {
        let network = Network::new();
        let (client, server) = network.connect();
        client
            .0
            .set_write_timeout(Some(Duration::from_secs(30)))
            .unwrap();
        thread::scope(|scope| {
            scope.spawn(|| answer_early(server));
            let data = vec![1; 100_000];
            let error = loop {
                let mut sender = &client;
                if let Err(error) = sender.write_all(&data) {
                    break error;
                }
            };
            assert_ne!(error.kind(), ErrorKind::WouldBlock);
        });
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
            let client = network.client();
            // It may be closed before everything is sent.
            let _ = (&client).write_all(request);
            let _ = client.0.shutdown(Shutdown::Write);
            let _ = (&client).read_to_end(&mut Vec::new());

            // Not in chunks
            let mut client = network.client().0;
            let _ = client.write_all(request);
            let _ = client.shutdown(Shutdown::Write);
            let _ = client.read_to_end(&mut Vec::new());
        }
        network.connect();
    }

    #[test]
    fn further_connections_wait_for_a_free_place() {
        let slots = Arc::new(Slots::new(1));
        let first = Slots::take(&slots);
        thread::scope(|scope| {
            let second = scope.spawn(|| Slots::take(&slots));
            sleep(Duration::from_millis(50));
            assert!(!second.is_finished());
            // As after a panic in one connection
            let _ = scope
                .spawn(move || {
                    let _first = first;
                    panic!("expected by this test");
                })
                .join();
            second.join().unwrap();
        });
    }

    #[test]
    fn hundreds_of_idle_connections_do_not_get_in_the_way() {
        let network = Network::new();
        let _idle: Vec<_> = (0..300).map(|_| network.client()).collect();
        network.connect();
    }
}

//! Passes on connections between programs in the VM and the host, see [`hotdesk_chunks`]: those of the programs to the
//! proxy on the host, and those of the host to ports in the VM.
//!
//! Every connection has threads of its own, so one that is slow, broken or even panics does not affect
//! the others.

mod ports;

use std::{
    io,
    net::{TcpListener, TcpStream},
    os::unix::net::UnixStream,
    thread::{Builder, scope, sleep},
    time::Duration,
};

use hotdesk_chunks::{Places, Reader, STACK, pass_on};
use tracing::warn;

pub use crate::ports::serve_ports;

/// Further ones wait until another has ended. The host accepts 1000 at once.
const MAX_CONNECTIONS: usize = 900;

/// Never returns. `connect` opens a connection to the host, over whatever kind of socket.
pub fn serve(listener: &TcpListener, connect: impl Fn() -> io::Result<UnixStream> + Sync) {
    serve_with(listener, &connect, MAX_CONNECTIONS);
}

fn serve_with(
    listener: &TcpListener,
    connect: &(impl Fn() -> io::Result<UnixStream> + Sync),
    max_connections: usize,
) {
    let accept = || Ok(listener.accept()?.0);
    let handle = |program: TcpStream| {
        // The program only learns that the connection is closed.
        match connect() {
            Ok(host) => drop(pass_on(&program, &host, Reader::of(&host))),
            Err(error) => warn!("cannot connect to the proxy on the host: {error}"),
        }
    };
    accept_all(accept, &handle, max_connections);
}

/// Handles each connection in a thread of its own. Never returns.
fn accept_all<C: Send>(
    accept: impl Fn() -> io::Result<C>,
    handle: &(impl Fn(C) + Sync),
    max_connections: usize,
) {
    let places = Places::new(max_connections);
    scope(|scope| {
        loop {
            let place = places.take();
            match accept() {
                Ok(connection) => {
                    // If there cannot be another thread, this closes the connection.
                    let _ = Builder::new()
                        .stack_size(STACK)
                        .spawn_scoped(scope, move || {
                            let _place = place;
                            handle(connection);
                        });
                }
                // Probably, there are too many open files.
                Err(_) => sleep(Duration::from_millis(100)),
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use hotdesk_chunks::Writer;
    use std::{
        io::{ErrorKind, Read, Write},
        net::{Shutdown, SocketAddr, TcpStream},
        sync::{
            Mutex, PoisonError,
            mpsc::{Receiver, channel},
        },
        thread,
    };

    /// A bridge, and the connections that it opens to the host.
    fn bridge(max_connections: usize) -> (SocketAddr, Receiver<UnixStream>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let (sender, hosts) = channel();
        thread::spawn(move || {
            let connect = || {
                let (host, other_end) = UnixStream::pair()?;
                sender.send(other_end).unwrap();
                Ok(host)
            };
            serve_with(&listener, &connect, max_connections);
        });
        (address, hosts)
    }

    fn read_all(mut stream: impl Read) -> Vec<u8> {
        let mut data = Vec::new();
        stream.read_to_end(&mut data).unwrap();
        data
    }

    #[test]
    fn further_connections_wait_for_a_free_place() {
        let (address, hosts) = bridge(1);
        let first = TcpStream::connect(address).unwrap();
        let first_host = hosts.recv().unwrap();
        let mut second = TcpStream::connect(address).unwrap();
        second.write_all(b"early").unwrap();
        second.shutdown(Shutdown::Write).unwrap();
        let wait = Duration::from_millis(50);
        assert!(hosts.recv_timeout(wait).is_err());
        drop((first, first_host));
        assert_eq!(read_all(Reader::new(hosts.recv().unwrap())), b"early");
    }

    #[test]
    fn a_host_that_does_not_answer_or_a_panic_only_concern_one_connection() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let (sender, calls) = channel();
        thread::spawn(move || {
            let calls = Mutex::new(calls);
            let connect = || {
                let answer: Option<io::Result<UnixStream>> = calls
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .recv()
                    .unwrap();
                answer.expect("expected by this test")
            };
            serve_with(&listener, &connect, 1);
        });
        sender
            .send(Some(Err(ErrorKind::ConnectionReset.into())))
            .unwrap();
        assert_eq!(read_all(TcpStream::connect(address).unwrap()), b"");
        sender.send(None).unwrap();
        assert_eq!(read_all(TcpStream::connect(address).unwrap()), b"");
        let (host, other_end) = UnixStream::pair().unwrap();
        sender.send(Some(Ok(host))).unwrap();
        let program = TcpStream::connect(address).unwrap();
        let mut chunks = Writer::new(&other_end);
        chunks.write_all(b"works").unwrap();
        chunks.end().unwrap();
        assert_eq!(read_all(program), b"works");
    }
}

//! Names of sessions in the browser, such as `fix-login.hotdesk.localhost`.
//!
//! This finds out which session a new connection is for, and answers if there is none. It only looks at the first request,
//! and does not take anything away from the connection. So whoever gets the connection afterwards gets all of it, and one
//! connection never leads to two sessions.
//!
//! What arrives is not trusted: every website can let the browser send requests to this computer.

mod page;
mod request;

use std::{
    io,
    net::TcpStream,
    thread::sleep,
    time::{Duration, Instant},
};

pub use crate::{page::Page, request::Request};

/// Every name ends like this. Browsers know without asking anybody that it means this computer.
const DOMAIN: &str = "hotdesk.localhost";

/// Longer than what servers usually accept, and shorter than what the system keeps for us
const MAX_HEAD: usize = 32 << 10;

/// How long a client may take for the head of its first request.
const PATIENCE: Duration = Duration::from_secs(10);

/// How long to wait for more if what has arrived may be HTTP or not
const DOUBT: Duration = Duration::from_secs(1);

const PAUSE: Duration = Duration::from_millis(5);

/// Where a browser finds this session
pub fn url(name: &str, port: u16) -> String {
    format!("http://{name}.{DOMAIN}:{port}")
}

/// What the first request on this connection asks for. Everything stays there to be read again. Call this when something
/// has arrived. Fails if the client takes too long, or as soon as `goes_on` returns false.
pub fn read(client: &TcpStream, goes_on: impl Fn() -> bool) -> io::Result<Request> {
    let start = Instant::now();
    let mut buffer = vec![0; MAX_HEAD];
    loop {
        let length = client.peek(&mut buffer)?;
        let head = buffer.get(..length).unwrap_or_default();
        if let Some(request) = request::parse(head) {
            return Ok(request);
        }
        if length == 0 {
            return Ok(Request::Other);
        }
        if length == MAX_HEAD {
            return Ok(request::unclear(head));
        }
        if start.elapsed() > DOUBT && !request::is_http(head) {
            return Ok(Request::Other);
        }
        if start.elapsed() > PATIENCE || !goes_on() {
            return Err(io::ErrorKind::TimedOut.into());
        }
        // The system would not wait, because something is there. Nearly always, the first piece has everything.
        sleep(PAUSE);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        io::{Read, Write},
        net::TcpListener,
        thread::spawn,
    };

    fn connection() -> (TcpStream, TcpStream) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        (client, listener.accept().unwrap().0)
    }

    #[test]
    fn a_request_can_arrive_in_pieces() {
        let head = b"GET / HTTP/1.1\r\nHost: a.hotdesk.localhost:3000\r\n\r\n";
        let (mut client, mut server) = connection();
        let sender = spawn(move || {
            for piece in head.chunks(7) {
                client.write_all(piece).unwrap();
                sleep(PAUSE);
            }
            client
        });
        let request = read(&server, || true).unwrap();
        assert_eq!(request, Request::Session("a".to_owned()));
        // Nothing is missing.
        let _client = sender.join().unwrap();
        let mut found = vec![0; head.len()];
        server.read_exact(&mut found).unwrap();
        assert_eq!(found, head);
    }

    #[test]
    fn nobody_waits_for_long() {
        let (mut client, server) = connection();
        client.write_all(b"GET / HTTP/1.1\r\nHost: a").unwrap();
        assert!(read(&server, || false).is_err());

        // It could still become a request.
        let (mut client, server) = connection();
        client.write_all(b"HELLO").unwrap();
        let start = Instant::now();
        assert_eq!(read(&server, || true).unwrap(), Request::Other);
        assert!(start.elapsed() < DOUBT * 3);
        drop(client);
        let (client, server) = connection();
        drop(client);
        assert_eq!(read(&server, || true).unwrap(), Request::Other);
    }

    #[test]
    fn a_long_head_is_not_kept() {
        for (host, expected) in [
            ("a.hotdesk.localhost", Request::Unclear),
            ("localhost", Request::Foreign),
        ] {
            let (mut client, server) = connection();
            let sender = spawn(move || {
                let head = format!("GET / HTTP/1.1\r\nHost: {host}\r\nX: ");
                let _ = client.write_all(head.as_bytes());
                let _ = client.write_all(&vec![b'a'; MAX_HEAD]);
                client
            });
            assert_eq!(read(&server, || true).unwrap(), expected);
            drop(server);
            sender.join().unwrap();
        }
    }
}

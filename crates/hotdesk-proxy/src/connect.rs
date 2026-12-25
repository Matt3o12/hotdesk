//! Connections to servers, over IPv6 or IPv4.

use std::{
    fmt,
    io::{self, Error, ErrorKind},
    net::{SocketAddr, TcpStream, ToSocketAddrs},
    os::fd::OwnedFd,
    time::{Duration, Instant},
};

use rustix::{
    event::{PollFd, PollFlags, Timespec, poll},
    io::{Errno, ioctl_fioclex, ioctl_fionbio},
    net::{AddressFamily, SocketType, socket, sockopt},
};

/// Of one host. Nobody waits until even this many have failed.
pub const MAX_ADDRESSES: usize = 6;

/// How long an address has the only chance. The value is that of RFC 8305.
const HEAD_START: Duration = Duration::from_millis(250);

/// For all addresses together. Most programs give up earlier, and can still do so.
const TIMEOUT: Duration = Duration::from_secs(60);

/// Keeps routers from forgetting a connection that is idle, and notices if the server is gone.
const KEEP_ALIVE: Duration = Duration::from_secs(60);

/// Nobody knows an address for the host.
#[derive(Debug)]
pub struct UnknownName(Error);

impl fmt::Display for UnknownName {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        self.0.fmt(f)
    }
}

impl std::error::Error for UnknownName {}

/// Finds the host as every program on this computer does.
pub fn connect(host: &str, port: u16) -> io::Result<TcpStream> {
    let addresses = (host, port)
        .to_socket_addrs()
        .map_err(|error| Error::new(ErrorKind::HostUnreachable, UnknownName(error)))?;
    let server = race(&alternate(addresses.collect()), begin)?;
    server.set_nodelay(true)?;
    sockopt::set_socket_keepalive(&server, true)?;
    sockopt::set_tcp_keepidle(&server, KEEP_ALIVE)?;
    Ok(server)
}

/// Keeps the order of the system, but IPv6 and IPv4 take turns. Otherwise, a host with many addresses
/// would take long if one of the two does not work.
fn alternate(addresses: Vec<SocketAddr>) -> Vec<SocketAddr> {
    let starts_with_v6 = addresses.first().is_some_and(SocketAddr::is_ipv6);
    let (first, second): (Vec<_>, Vec<_>) = addresses
        .into_iter()
        .partition(|address| address.is_ipv6() == starts_with_v6);
    let mut second = second.into_iter();
    let mut result = Vec::new();
    for address in first {
        result.push(address);
        result.extend(second.next());
    }
    result.extend(second);
    result.truncate(MAX_ADDRESSES);
    result
}

/// Tries one address after the other without giving up on the earlier ones. The first connection
/// wins, and the first error counts if there is none.
///
/// `begin` starts to connect and does not wait.
fn race(
    addresses: &[SocketAddr],
    begin: impl Fn(&SocketAddr) -> io::Result<OwnedFd>,
) -> io::Result<TcpStream> {
    let deadline = Instant::now() + TIMEOUT;
    let mut remaining = addresses.iter();
    let mut attempts: Vec<OwnedFd> = Vec::new();
    let mut first_error = None;
    loop {
        if let Some(address) = remaining.next() {
            match begin(address) {
                Ok(attempt) => attempts.push(attempt),
                Err(error) => {
                    first_error.get_or_insert(error);
                    continue;
                }
            }
        }
        if attempts.is_empty() {
            return Err(first_error.unwrap_or_else(|| ErrorKind::HostUnreachable.into()));
        }
        let until = if remaining.len() == 0 {
            deadline
        } else {
            deadline.min(Instant::now() + HEAD_START)
        };
        if let Some(position) = wait(&attempts, until)? {
            let attempt = attempts.swap_remove(position);
            match sockopt::socket_error(&attempt)? {
                Ok(()) => {
                    ioctl_fionbio(&attempt, false)?;
                    return Ok(attempt.into());
                }
                // The next address does not have to wait any longer.
                Err(error) => {
                    first_error.get_or_insert(error.into());
                }
            }
        }
        if Instant::now() >= deadline {
            return Err(ErrorKind::TimedOut.into());
        }
    }
}

fn begin(address: &SocketAddr) -> io::Result<OwnedFd> {
    let family = if address.is_ipv6() {
        AddressFamily::INET6
    } else {
        AddressFamily::INET
    };
    let attempt = socket(family, SocketType::STREAM, None)?;
    ioctl_fioclex(&attempt)?;
    ioctl_fionbio(&attempt, true)?;
    match rustix::net::connect(&attempt, address) {
        Ok(()) | Err(Errno::INPROGRESS | Errno::INTR) => Ok(attempt),
        Err(error) => Err(error.into()),
    }
}

/// The position of one that has a result, or nothing if time is up.
fn wait(attempts: &[OwnedFd], until: Instant) -> io::Result<Option<usize>> {
    let mut fds: Vec<_> = attempts
        .iter()
        .map(|attempt| PollFd::new(attempt, PollFlags::OUT))
        .collect();
    loop {
        let left = until.saturating_duration_since(Instant::now());
        let timeout = Timespec::try_from(left).map_err(Error::other)?;
        match poll(&mut fds, Some(&timeout)) {
            Ok(_) => return Ok(fds.iter().position(|fd| !fd.revents().is_empty())),
            Err(Errno::INTR) => {}
            Err(error) => return Err(error.into()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{io::Write, net::TcpListener, os::unix::net::UnixStream};

    fn addresses(list: &[&str]) -> Vec<SocketAddr> {
        list.iter().map(|text| text.parse().unwrap()).collect()
    }

    #[test]
    fn both_versions_take_turns() {
        let mixed = addresses(&["[::1]:1", "[::2]:1", "[::3]:1", "1.1.1.1:1", "2.2.2.2:1"]);
        let expected = addresses(&["[::1]:1", "1.1.1.1:1", "[::2]:1", "2.2.2.2:1", "[::3]:1"]);
        assert_eq!(alternate(mixed), expected);
        assert_eq!(alternate(vec!["1.1.1.1:1".parse().unwrap(); 50]).len(), 6);
    }

    #[test]
    fn an_address_that_does_not_work_is_skipped() {
        let server = TcpListener::bind("127.0.0.1:0").unwrap();
        let good = server.local_addr().unwrap();
        let refused = "[::1]:1".parse().unwrap();
        let connection = race(&[refused, good], begin).unwrap();
        assert_eq!(connection.peer_addr().unwrap(), good);

        // No real address is certain to stay silent, because some networks accept every connection. This stands in
        // for one: like a connection without an answer, a full socket is never ready.
        let (mut full, _other) = UnixStream::pair().unwrap();
        full.set_nonblocking(true).unwrap();
        while full.write(&[0; 1024]).is_ok() {}
        let silent = "192.0.2.1:80".parse().unwrap();
        let start = Instant::now();
        let connection = race(&[silent, good], |address| {
            if *address == silent {
                Ok(full.try_clone()?.into())
            } else {
                begin(address)
            }
        })
        .unwrap();
        assert_eq!(connection.peer_addr().unwrap(), good);
        let duration = start.elapsed();
        assert!(duration >= HEAD_START, "{duration:?}");
        assert!(duration < Duration::from_secs(5), "{duration:?}");
    }

    #[test]
    fn the_first_error_is_reported() {
        let refused = addresses(&["127.0.0.1:1", "127.0.0.1:1"]);
        assert_eq!(
            race(&refused, begin).unwrap_err().kind(),
            ErrorKind::ConnectionRefused
        );
        assert!(race(&[], begin).is_err());
        // Cannot be a name
        assert!(connect("a\0b", 1).is_err());
    }
}

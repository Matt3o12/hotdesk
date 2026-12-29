//! Which ports of the host are free, and how to take them.

use std::{
    io::{self, ErrorKind},
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, TcpListener},
    os::fd::OwnedFd,
};

use anyhow::{Error, Result, anyhow};
use rustix::io::Errno;
use socket2::{Domain, Socket, Type};

/// How many of the next ports are tried if one is not available
const NEXT: u16 = 10;

/// How many random ones are tried after that. The system only chooses ports that are free on one address, so the others
/// can be taken.
const RANDOM: u16 = 20;

/// macOS does not allow more.
const BACKLOG: i32 = 128;

/// A port of the host, on all addresses that only the host itself can reach, and maybe on one more
pub struct Place {
    pub port: u16,
    /// Others can reach it here, too.
    pub address: Option<Ipv4Addr>,
    pub listeners: Vec<TcpListener>,
    /// They only keep other programs away. On macOS, whoever tries it under another address of
    /// this computer is not refused, but waits in vain. Nobody but us having `localhost` is worth more.
    _reserved: Vec<OwnedFd>,
}

/// Takes exactly this port, for this one of the VM. Others can only reach it if there is an address for them.
pub fn take(port: u16, vm: u16, address: Option<Ipv4Addr>) -> Result<Place> {
    listen(port, address).map_err(|error| match address {
        // One of `localhost` that is missing is no error.
        Some(address) if error.kind() == ErrorKind::AddrNotAvailable => {
            anyhow!("this computer does not have the address {address}")
        }
        _ => explain(port, vm, address, error),
    })
}

/// Takes the port with the same number as in the VM, one of the next ones, or any other one.
pub fn choose(wanted: u16) -> Result<Place> {
    let next = (0..=NEXT)
        .filter_map(|more| wanted.checked_add(more))
        .map(Ok);
    for port in next.chain((0..RANDOM).map(|_| random())) {
        match port.and_then(|port| listen(port, None)) {
            Err(error) if is_unavailable(&error) => {}
            result => return result.map_err(|error| explain(wanted, wanted, None, error)),
        }
    }
    Err(anyhow!("hotdesk cannot find a free port on this computer"))
}

/// Takes a port for each of these, in the same order. Whoever has to use another one does not get one that a later one
/// wants.
pub fn choose_all(ports: &[u16]) -> Vec<Result<Place>> {
    let places: Vec<_> = ports
        .iter()
        .map(|port| (*port, listen(*port, None)))
        .collect();
    let choose = |(port, place): (u16, io::Result<Place>)| match place {
        Err(error) if is_unavailable(&error) => choose(port),
        result => result.map_err(|error| explain(port, port, None, error)),
    };
    places.into_iter().map(choose).collect()
}

/// Whether a session could have this port now. Uses it for a moment to find out.
pub fn is_free(port: u16) -> bool {
    listen(port, None).is_ok()
}

/// Somebody else has the port, or it needs special rights. Another one can still work.
fn is_unavailable(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        ErrorKind::AddrInUse | ErrorKind::PermissionDenied
    )
}

fn random() -> io::Result<u16> {
    let socket = bind(Ipv4Addr::LOCALHOST.into(), 0)?;
    let address = socket.local_addr()?.as_socket();
    address
        .map(|address| address.port())
        .ok_or_else(|| ErrorKind::AddrNotAvailable.into())
}

/// What the user can run to make this port available.
pub fn command(port: u16, vm: u16, address: Option<Ipv4Addr>) -> String {
    let address = address.map(|address| format!("{address}:"));
    format!("hotdesk forward {}{port}:{vm}", address.unwrap_or_default())
}

/// A free port near this one, for a suggestion.
pub fn next_free(port: u16) -> Option<u16> {
    (1..=NEXT)
        .filter_map(|more| port.checked_add(more))
        .find(|port| is_free(*port))
}

fn explain(port: u16, vm: u16, address: Option<Ipv4Addr>, error: io::Error) -> Error {
    match error.kind() {
        ErrorKind::AddrInUse => anyhow!("port {port} is in use on this computer"),
        ErrorKind::PermissionDenied => anyhow!(
            "hotdesk may not use port {port} of this computer, because those below 1024 need special rights. \
             '{}' chooses another one",
            command(port.saturating_add(8000), vm, address)
        ),
        _ => Error::new(error).context(format!("cannot use port {port} of this computer")),
    }
}

/// A port that nobody can reach yet. On macOS, nobody else can get it any more. On Linux, somebody else still can until
/// one of both listens, and the other one fails then.
struct Bound {
    port: u16,
    address: Option<Ipv4Addr>,
    /// The one for others is last.
    sockets: Vec<Socket>,
    reserved: Vec<OwnedFd>,
}

fn listen(port: u16, address: Option<Ipv4Addr>) -> io::Result<Place> {
    bind_all(port, address)?.listen()
}

/// `localhost` means either of two addresses. It must not lead to another program for one of them, so this takes both
/// or none, and the additional address only with them. That is never one of IPv6.
fn bind_all(port: u16, address: Option<Ipv4Addr>) -> io::Result<Bound> {
    let is_for_all = address == Some(Ipv4Addr::UNSPECIFIED);
    let mut sockets = Vec::new();
    let mut reserved = Vec::new();
    // A program that listens on all addresses gets connections to `localhost`, too. macOS would let us take them away
    // from it, also if it starts later. Linux refuses that by itself.
    if cfg!(target_os = "macos") {
        if !is_for_all {
            reserved.push(bind(Ipv4Addr::UNSPECIFIED.into(), port)?.into());
        }
        reserved.extend(if_possible(bind(Ipv6Addr::UNSPECIFIED.into(), port))?.map(Into::into));
    }
    // On Linux, all addresses include this one.
    if cfg!(target_os = "macos") || !is_for_all {
        sockets.push(bind(Ipv4Addr::LOCALHOST.into(), port)?);
    }
    sockets.extend(if_possible(bind(Ipv6Addr::LOCALHOST.into(), port))?);
    if let Some(address) = address {
        sockets.push(bind(address.into(), port)?);
    }
    Ok(Bound {
        port,
        address,
        sockets,
        reserved,
    })
}

impl Bound {
    /// In this order, others can only reach it if nothing has failed.
    fn listen(self) -> io::Result<Place> {
        for socket in &self.sockets {
            socket.set_nonblocking(true)?;
        }
        for socket in &self.sockets {
            socket.listen(BACKLOG)?;
        }
        Ok(Place {
            port: self.port,
            address: self.address,
            listeners: self.sockets.into_iter().map(Into::into).collect(),
            _reserved: self.reserved,
        })
    }
}

fn bind(address: IpAddr, port: u16) -> io::Result<Socket> {
    let address = SocketAddr::new(address, port);
    let socket = Socket::new(Domain::for_address(address), Type::STREAM, None)?;
    // Without this, a port cannot be used for some time after its last connection.
    socket.set_reuse_address(true)?;
    if address.is_ipv6() {
        socket.set_only_v6(true)?;
    }
    socket.bind(&address.into())?;
    Ok(socket)
}

/// Nothing if this computer has no IPv6. Nobody else can use the address then either.
fn if_possible(result: io::Result<Socket>) -> io::Result<Option<Socket>> {
    let is_missing = |error: &io::Error| {
        error.kind() == ErrorKind::AddrNotAvailable
            || error.raw_os_error() == Some(Errno::AFNOSUPPORT.raw_os_error())
    };
    match result {
        Err(error) if is_missing(&error) => Ok(None),
        result => result.map(Some),
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use std::{
        net::TcpStream,
        process,
        sync::atomic::{AtomicU16, Ordering},
    };

    /// A free port with some free ones after it, which no other test uses. Those that the system chooses are all close
    /// to each other.
    pub fn free() -> u16 {
        static COUNT: AtomicU16 = AtomicU16::new(0);
        // For each of the tests that run at the same time on this computer
        const PORTS: u16 = 400;
        let before = COUNT.fetch_add(1, Ordering::Relaxed) * (NEXT + 1);
        assert!(before + NEXT < PORTS, "too many tests for these ports");
        let start = 10_000 + u16::try_from(process::id() % 55).unwrap() * PORTS + before;
        (start..u16::MAX).find(|port| is_free(*port)).unwrap()
    }

    /// A program that listens on this address
    fn program(address: &str) -> (TcpListener, u16) {
        let port = free();
        (TcpListener::bind((address, port)).unwrap(), port)
    }

    #[test]
    fn a_port_is_only_taken_if_nobody_uses_it_for_localhost() {
        for address in ["127.0.0.1", "::1", "0.0.0.0", "::"] {
            let (program, port) = program(address);
            let error = take(port, 1, None).err().unwrap().to_string();
            assert_eq!(error, format!("port {port} is in use on this computer"));
            assert!(!is_free(port));
            assert_ne!(choose(port).unwrap().port, port, "{address}");
            // The failure did not keep the other address.
            drop(program);
            let place = take(port, 1, None).unwrap();
            assert_eq!(place.listeners.len(), 2);
            for listener in &place.listeners {
                assert!(listener.local_addr().unwrap().ip().is_loopback());
            }
            assert!(take(port, 1, None).is_err());
            // Neither does a program get it that starts later.
            for address in ["127.0.0.1", "::1", "0.0.0.0", "::"] {
                let error = TcpListener::bind((address, port)).unwrap_err();
                assert_eq!(error.kind(), ErrorKind::AddrInUse, "{address}");
            }
            // It is free again at once, also after a connection.
            let client = TcpStream::connect(("127.0.0.1", port)).unwrap();
            drop(place);
            drop(client);
            drop(TcpListener::bind((address, port)).unwrap());
        }
    }

    /// An address of a computer with Linux that is not `localhost`, but that only itself can reach
    pub const OTHER: Ipv4Addr = Ipv4Addr::new(127, 0, 0, 2);

    /// Takes the address as another program does. On macOS, tests only listen on `localhost`, because the system could ask
    /// the user about anything else. The port is taken without that, too.
    fn occupy(address: &str, port: u16) -> io::Result<OwnedFd> {
        let address = SocketAddr::new(address.parse().unwrap(), port);
        if cfg!(target_os = "linux") || address.ip().is_loopback() {
            return TcpListener::bind(address).map(Into::into);
        }
        let socket = Socket::new(Domain::for_address(address), Type::STREAM, None)?;
        socket.set_reuse_address(true)?;
        socket.bind(&address.into())?;
        Ok(socket.into())
    }

    #[test]
    fn others_only_reach_the_address_that_was_asked_for() {
        let localhost = [
            IpAddr::from(Ipv4Addr::LOCALHOST),
            Ipv6Addr::LOCALHOST.into(),
        ];
        let other = cfg!(target_os = "linux").then_some(OTHER);
        for address in [Some(Ipv4Addr::UNSPECIFIED), other, None] {
            let port = free();
            let bound = bind_all(port, address).unwrap();
            let ips: Vec<_> = bound
                .sockets
                .iter()
                .map(|socket| socket.local_addr().unwrap().as_socket().unwrap().ip())
                .collect();
            for (ip, socket) in ips.iter().zip(&bound.sockets) {
                let is_wanted = address.is_some_and(|address| *ip == address);
                assert!(localhost.contains(ip) || is_wanted, "{ip}");
                // Otherwise, it could be reached with IPv4, too.
                assert!(ip.is_ipv4() || socket.only_v6().unwrap());
            }
            if let Some(address) = address {
                assert_eq!(ips.last(), Some(&address.into()));
            }
            let assert_taken = || {
                for ip in ["127.0.0.1", "::1", "0.0.0.0", "::"] {
                    let error = occupy(ip, port).unwrap_err();
                    assert_eq!(error.kind(), ErrorKind::AddrInUse, "{ip}");
                }
            };
            if cfg!(target_os = "macos") && address.is_some() {
                assert_taken();
                continue;
            }
            let place = bound.listen().unwrap();
            assert_taken();
            assert_eq!(place.address, address);
            for ip in localhost {
                assert!(TcpStream::connect((ip, port)).is_ok(), "{ip}");
            }
            if cfg!(target_os = "linux") {
                let is_open = TcpStream::connect((OTHER, port)).is_ok();
                assert_eq!(is_open, address.is_some());
            }
        }
    }

    #[test]
    fn a_wider_port_is_all_or_nothing() {
        let other = cfg!(target_os = "linux").then_some(OTHER);
        for address in ["127.0.0.1", "::1", "0.0.0.0", "::"] {
            let port = free();
            let program = occupy(address, port).unwrap();
            for wanted in [Some(Ipv4Addr::UNSPECIFIED), other].into_iter().flatten() {
                assert!(bind_all(port, Some(wanted)).is_err(), "{address}");
            }
            // The failure has kept nothing.
            drop(program);
            assert!(is_free(port), "{address}");
        }
        // Nobody has this address, which is only for documentation.
        let port = free();
        let error = take(port, 1, Some(Ipv4Addr::new(192, 0, 2, 1)));
        assert_eq!(
            error.err().unwrap().to_string(),
            "this computer does not have the address 192.0.2.1"
        );
        assert!(is_free(port));
    }

    #[test]
    fn the_next_ones_are_tried_before_random_ones() {
        let port = free();
        assert_eq!(choose(port).unwrap().port, port);
        // Other programs can have some of them, too.
        let mut taken = vec![take(port, 1, None).unwrap()];
        let near = port + 1..=port + NEXT;
        for _ in near.clone() {
            if !near.clone().any(is_free) {
                break;
            }
            let place = choose(port).unwrap();
            assert!(near.contains(&place.port), "{}", place.port);
            assert!(taken.iter().all(|other| other.port < place.port));
            taken.push(place);
        }
        let random = choose(port).unwrap();
        assert!(!near.contains(&random.port) && random.port != port);
        // It has all addresses, like every other one.
        assert_eq!(random.listeners.len(), 2);
        for address in ["127.0.0.1", "::1", "0.0.0.0", "::"] {
            let error = TcpListener::bind((address, random.port)).unwrap_err();
            assert_eq!(error.kind(), ErrorKind::AddrInUse, "{address}");
        }
    }

    #[test]
    fn nobody_gets_a_port_that_another_one_wants() {
        let (_program, first) = program("127.0.0.1");
        // Without the second one, the first one would get this.
        let second = choose(first).unwrap().port;
        let ports: Vec<_> = choose_all(&[first, second])
            .into_iter()
            .map(|place| place.unwrap().port)
            .collect();
        assert_eq!(ports[1], second);
        assert!(ports[0] != first && ports[0] != second, "{ports:?}");
    }

    #[test]
    fn errors_are_explained() {
        let explain =
            |address| explain(443, 3000, address, ErrorKind::PermissionDenied.into()).to_string();
        let error = explain(None);
        assert!(error.contains("port 443 of this computer"), "{error}");
        assert!(error.contains("'hotdesk forward 8443:3000'"), "{error}");
        // Not a port that is only for this computer
        let error = explain(Some(Ipv4Addr::UNSPECIFIED));
        assert!(
            error.contains("'hotdesk forward 0.0.0.0:8443:3000'"),
            "{error}"
        );
    }

    #[test]
    fn after_the_last_port_there_are_only_random_ones() {
        let _last = take(u16::MAX, 1, None);
        assert_ne!(choose(u16::MAX).unwrap().port, u16::MAX);
    }
}

//! Which ports of the host are free, and how to take them.

use std::{
    io::{self, ErrorKind},
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, TcpListener},
    os::fd::OwnedFd,
};

use anyhow::{Error, Result, anyhow};
use rustix::io::Errno;
use socket2::{Domain, Socket, Type};

/// How many further ports are tried if one is taken.
const MAX_TRIES: u16 = 100;

/// macOS does not allow more.
const BACKLOG: i32 = 128;

/// A port of the host, on all addresses that only the host itself can reach
pub struct Place {
    pub port: u16,
    pub listeners: Vec<TcpListener>,
    /// They only keep other programs away. On macOS, whoever tries it under another address of
    /// this computer is not refused, but waits in vain. Nobody but us having `localhost` is worth more.
    pub reserved: Vec<OwnedFd>,
}

/// Takes exactly this port, for this one of the VM.
pub fn take(port: u16, vm: u16) -> Result<Place> {
    listen(port).map_err(|error| explain(port, vm, error))
}

/// Takes the port with the same number as in the VM, or the next free one.
pub fn take_next(wanted: u16) -> Result<Place> {
    for port in wanted..=wanted.saturating_add(MAX_TRIES) {
        match listen(port) {
            Err(error) if error.kind() == ErrorKind::AddrInUse => {}
            // The next ones may need special rights, too, but the reason is that the wanted one is in use.
            Err(error) if error.kind() == ErrorKind::PermissionDenied && port != wanted => {}
            result => return result.map_err(|error| explain(port, wanted, error)),
        }
    }
    Err(anyhow!(
        "port {wanted} is in use on this computer, and hotdesk can use none of the next {MAX_TRIES} either"
    ))
}

/// Takes a port for each of these, in the same order. Whoever has to use another one does not get one that a later one
/// wants.
pub fn take_all(ports: &[u16]) -> Vec<Result<Place>> {
    let places: Vec<_> = ports.iter().map(|port| (*port, listen(*port))).collect();
    let take = |(port, place): (u16, io::Result<Place>)| match place {
        Err(error) if error.kind() == ErrorKind::AddrInUse => take_next(port),
        result => result.map_err(|error| explain(port, port, error)),
    };
    places.into_iter().map(take).collect()
}

/// Which port of the host each of these would get now. Uses them only for a moment.
pub fn preview(ports: &[u16]) -> Vec<Result<u16>> {
    let places = take_all(ports).into_iter();
    places.map(|place| place.map(|place| place.port)).collect()
}

fn explain(port: u16, vm: u16, error: io::Error) -> Error {
    match error.kind() {
        ErrorKind::AddrInUse => anyhow!("port {port} is in use on this computer"),
        ErrorKind::PermissionDenied => anyhow!(
            "hotdesk may not use port {port} of this computer, because those below 1024 need special rights. \
             'hotdesk forward {}:{vm}' chooses another one",
            port.saturating_add(8000)
        ),
        _ => Error::new(error).context(format!("cannot use port {port} of this computer")),
    }
}

/// `localhost` means either of two addresses. It must not lead to another program for one of them, so this takes both
/// or none.
fn listen(port: u16) -> io::Result<Place> {
    let mut reserved = Vec::new();
    // A program that listens on all addresses gets connections to `localhost`, too. macOS would let us take them away
    // from it, also if it starts later. Linux refuses that by itself.
    if cfg!(target_os = "macos") {
        reserved.push(bind(Ipv4Addr::UNSPECIFIED.into(), port)?.into());
        reserved.extend(if_possible(bind(Ipv6Addr::UNSPECIFIED.into(), port))?.map(Into::into));
    }
    let mut sockets = vec![bind(Ipv4Addr::LOCALHOST.into(), port)?];
    sockets.extend(if_possible(bind(Ipv6Addr::LOCALHOST.into(), port))?);
    let mut listeners = Vec::new();
    for socket in sockets {
        socket.listen(BACKLOG)?;
        socket.set_nonblocking(true)?;
        listeners.push(socket.into());
    }
    Ok(Place {
        port,
        listeners,
        reserved,
    })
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
        static NEXT: AtomicU16 = AtomicU16::new(0);
        // For other tests on the same computer
        let start = 10_000 + u16::try_from(process::id() % 100).unwrap() * 200;
        let start = start + NEXT.fetch_add(1, Ordering::Relaxed) * 10;
        take_next(start).unwrap().port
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
            let error = take(port, 1).err().unwrap().to_string();
            assert_eq!(error, format!("port {port} is in use on this computer"));
            assert!(take_next(port).unwrap().port > port, "{address}");
            // The failure did not keep the other address.
            drop(program);
            let place = take(port, 1).unwrap();
            assert_eq!(place.listeners.len(), 2);
            for listener in &place.listeners {
                assert!(listener.local_addr().unwrap().ip().is_loopback());
            }
            assert!(take(port, 1).is_err());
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

    #[test]
    fn nobody_gets_a_port_that_another_one_wants() {
        // The second one is the next free one after the first.
        let (_program, first) = program("127.0.0.1");
        let second = take_next(first).unwrap().port;
        let ports: Vec<_> = preview(&[first, second])
            .into_iter()
            .map(Result::unwrap)
            .collect();
        assert!(
            matches!(ports[..], [a, b] if a > second && b == second),
            "{ports:?}"
        );
        // Looking does not keep them.
        assert!(take(second, 1).is_ok());
    }

    #[test]
    fn errors_are_explained() {
        let error = explain(443, 3000, ErrorKind::PermissionDenied.into()).to_string();
        assert!(error.contains("port 443 of this computer"), "{error}");
        assert!(error.contains("'hotdesk forward 8443:3000'"), "{error}");
        // There are no further ones after the last.
        let _last = take(u16::MAX, 1);
        let error = take_next(u16::MAX).err().unwrap().to_string();
        assert!(error.starts_with("port 65535 is in use"), "{error}");
    }
}

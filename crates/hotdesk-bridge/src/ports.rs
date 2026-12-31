//! Connections of the host to ports in the VM.
//!
//! The host asks for each of them with a connection of its own, which only carries a few bytes: the number of a port,
//! big-endian in two bytes, and a secret. If a program listens there, this side opens a second connection to the host,
//! the tunnel, which starts with the secret, and answers with 1. Otherwise, the answer is 0. Whoever has asked closes the
//! first connection.
//!
//! The host cannot open the tunnel itself. On macOS, a connection from there that nobody reads for a while blocks all
//! others, also those for SSH. One that the VM has opened does not.

use std::{
    io::{self, ErrorKind, Read, Write},
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, TcpStream},
    os::unix::net::UnixStream,
    time::Duration,
};

use hotdesk_chunks::{Reader, pass_on};
use tracing::warn;

use crate::accept_all;

/// More than the host opens at once.
const MAX_CONNECTIONS: usize = 400;

/// How long the host may take to say what it wants, and a program to accept a connection.
const PATIENCE: Duration = Duration::from_secs(5);

const SECRET: usize = 16;

/// Never returns. `accept` waits for a connection of the host, over whatever kind of socket. Nobody else may be able
/// to open one. `connect` opens a tunnel to the host.
pub fn serve_ports(
    accept: impl Fn() -> io::Result<UnixStream>,
    connect: impl Fn() -> io::Result<UnixStream> + Sync,
) {
    let handle = |host: UnixStream| {
        // The host notices that its connection is closed.
        let _ = handle(host, &connect);
    };
    accept_all(accept, &handle, MAX_CONNECTIONS);
}

fn handle(mut host: UnixStream, connect: &impl Fn() -> io::Result<UnixStream>) -> io::Result<()> {
    host.set_read_timeout(Some(PATIENCE))?;
    let (mut port, mut secret) = ([0; 2], [0; SECRET]);
    host.read_exact(&mut port)?;
    host.read_exact(&mut secret)?;
    let Ok(program) = connect_program(u16::from_be_bytes(port)) else {
        return answer(host, 0);
    };
    let mut tunnel = connect().inspect_err(|error| {
        warn!("cannot open a tunnel to the host: {error}");
    })?;
    tunnel.write_all(&secret)?;
    answer(host, 1)?;
    pass_on(&program, &tunnel, Reader::of(&tunnel))
}

/// The host has to close the connection first, because macOS drops what is still on its way.
fn answer(mut host: UnixStream, answer: u8) -> io::Result<()> {
    host.write_all(&[answer])?;
    // It may be gone by now, which the tunnel notices.
    let _ = host.read(&mut [0]);
    Ok(())
}

/// Many programs only listen on one of the two addresses.
fn connect_program(port: u16) -> io::Result<TcpStream> {
    let connect = |address: IpAddr| {
        let program = TcpStream::connect_timeout(&SocketAddr::new(address, port), PATIENCE)?;
        // Linux connects a port with itself if nothing listens there and it chooses the same one for our side.
        if program.local_addr()? == program.peer_addr()? {
            return Err(ErrorKind::ConnectionRefused.into());
        }
        Ok(program)
    };
    connect(Ipv4Addr::LOCALHOST.into()).or_else(|_| connect(Ipv6Addr::LOCALHOST.into()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use hotdesk_chunks::Writer;
    use std::{
        net::TcpListener,
        sync::mpsc::{Receiver, Sender, channel},
        thread,
    };

    const SOME_SECRET: [u8; SECRET] = [7; SECRET];

    /// Everything that is sent here becomes a connection of the host. Also returns the tunnels.
    fn bridge() -> (Sender<UnixStream>, Receiver<UnixStream>) {
        let (sender, connections) = channel();
        let (tunnel, tunnels) = channel();
        thread::spawn(move || {
            let accept = || {
                let connection = connections.recv();
                // The test is over.
                Ok(connection.unwrap_or_else(|_| {
                    loop {
                        thread::park();
                    }
                }))
            };
            serve_ports(accept, || {
                let (ours, other_end) = UnixStream::pair()?;
                tunnel.send(other_end).map_err(io::Error::other)?;
                Ok(ours)
            });
        });
        (sender, tunnels)
    }

    /// Returns the answer.
    fn ask(bridge: &Sender<UnixStream>, port: u16) -> u8 {
        let (mut host, other_end) = UnixStream::pair().unwrap();
        bridge.send(other_end).unwrap();
        host.write_all(&port.to_be_bytes()).unwrap();
        host.write_all(&SOME_SECRET).unwrap();
        let mut answer = [0];
        host.read_exact(&mut answer).unwrap();
        answer[0]
    }

    #[test]
    fn programs_can_listen_on_either_address() {
        let (bridge, tunnels) = bridge();
        let mut addresses = vec!["127.0.0.1:0", "[::1]:0"];
        // macOS could ask the user about these, and this only runs in a VM anyway.
        if cfg!(target_os = "linux") {
            addresses.extend(["0.0.0.0:0", "[::]:0"]);
        }
        for address in addresses {
            let server = TcpListener::bind(address).unwrap();
            assert_eq!(ask(&bridge, server.local_addr().unwrap().port()), 1);
            let (mut program, _) = server.accept().unwrap();
            let mut tunnel = tunnels.recv().unwrap();
            let mut secret = [0; SECRET];
            tunnel.read_exact(&mut secret).unwrap();
            assert_eq!(secret, SOME_SECRET);
            let mut output = Writer::new(&tunnel);
            output.write_all(b"question").unwrap();
            output.end().unwrap();
            let mut question = String::new();
            program.read_to_string(&mut question).unwrap();
            assert_eq!(question, "question");
            program.write_all(b"answer").unwrap();
            drop(program);
            let mut answer = String::new();
            Reader::new(&tunnel).read_to_string(&mut answer).unwrap();
            assert_eq!(answer, "answer");
        }
    }

    #[test]
    fn the_host_learns_that_nothing_listens() {
        let (bridge, tunnels) = bridge();
        let server = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = server.local_addr().unwrap().port();
        drop(server);
        // One that is gone before it has said what it wants does not affect the others.
        drop(UnixStream::pair().map(|(_, end)| bridge.send(end)).unwrap());
        assert_eq!(ask(&bridge, port), 0);
        assert!(tunnels.try_recv().is_err());
    }
}

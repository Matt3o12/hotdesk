//! The program in the VM. Its standard input is the socket on which it accepts connections: those of programs in the
//! VM, or with the argument `ports`, those of the host.

#[cfg(target_os = "linux")]
fn main() -> std::io::Result<()> {
    use std::{
        env,
        io::stdin,
        net::TcpListener,
        os::{
            fd::{AsFd, OwnedFd},
            unix::net::UnixStream,
        },
    };

    use socket2::{Domain, SockAddr, Socket, Type};

    // Where the image promises to look for the proxy, and to open tunnels for connections of the host
    const HOST: u32 = 2;
    const PROXY: u32 = 1080;
    const TUNNELS: u32 = 1082;

    hotdesk_vm_log::start("hotdesk-bridge");
    // The standard library has no type of its own for vsock, and this one does the same.
    let stream = |socket: Socket| UnixStream::from(OwnedFd::from(socket));
    let connect = |port| {
        let socket = Socket::new(Domain::VSOCK, Type::STREAM, None)?;
        socket.connect(&SockAddr::vsock(HOST, port))?;
        Ok(stream(socket))
    };
    let input = stdin().as_fd().try_clone_to_owned()?;
    if env::args_os().nth(1).is_some_and(|mode| mode == "ports") {
        let listener = Socket::from(input);
        let accept = || {
            loop {
                let (socket, address) = listener.accept()?;
                // The kernel does not let programs in the VM connect to it, so this is only a second lock.
                if address
                    .as_vsock_address()
                    .is_some_and(|(cid, _)| cid == HOST)
                {
                    return Ok(stream(socket));
                }
            }
        };
        hotdesk_bridge::serve_ports(accept, || connect(TUNNELS));
    } else {
        hotdesk_bridge::serve(&TcpListener::from(input), || connect(PROXY));
    }
    Ok(())
}

#[cfg(not(target_os = "linux"))]
fn main() {
    eprintln!("this only works on Linux");
}

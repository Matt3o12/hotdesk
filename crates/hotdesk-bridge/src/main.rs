//! The program in the VM. Its standard input is the socket on which it accepts connections.

#[cfg(target_os = "linux")]
fn main() -> std::io::Result<()> {
    use std::{
        io::stdin,
        net::TcpListener,
        os::{
            fd::{AsFd, OwnedFd},
            unix::net::UnixStream,
        },
    };

    use socket2::{Domain, SockAddr, Socket, Type};

    // Where the image promises to look for the proxy
    const HOST: u32 = 2;
    const PORT: u32 = 1080;

    let listener = TcpListener::from(stdin().as_fd().try_clone_to_owned()?);
    hotdesk_bridge::serve(&listener, || {
        let socket = Socket::new(Domain::VSOCK, Type::STREAM, None)?;
        socket.connect(&SockAddr::vsock(HOST, PORT))?;
        // The standard library has no type of its own for it, and this one does the same.
        Ok(UnixStream::from(OwnedFd::from(socket)))
    });
    Ok(())
}

#[cfg(not(target_os = "linux"))]
fn main() {
    eprintln!("this only works on Linux");
}

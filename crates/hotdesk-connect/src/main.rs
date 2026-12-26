//! Helper that ssh runs to get a connection to a Unix socket.
//!
//! It opens the connection, passes it to ssh through standard output, and ends once ssh has it
//! (`ProxyUseFdpass` in ssh). A netcat that stays and copies the data is slower. Worse, it
//! waits forever when both directions are busy, because it does not read while it writes.

use std::{
    env,
    io::{IoSlice, stdout},
    mem::MaybeUninit,
    os::{
        fd::{AsFd, BorrowedFd},
        unix::net::UnixStream,
    },
};

use anyhow::{Context, Result};
use hotdesk_vm::greet;
use rustix::net::{SendAncillaryBuffer, SendAncillaryMessage, SendFlags, sendmsg};

fn main() -> Result<()> {
    let mut arguments = env::args_os().skip(1);
    let socket = arguments
        .next()
        .context("usage: hotdesk-connect SOCKET [GREETING] (only meant to be run by ssh)")?;
    let mut connection = UnixStream::connect(&socket)
        .with_context(|| format!("cannot connect to {}", socket.display()))?;
    if let Some(greeting) = arguments.next() {
        greet(&mut connection, greeting.as_encoded_bytes()).context("the VM does not answer")?;
    }
    pass(stdout().as_fd(), connection.as_fd()).context("cannot pass the connection to ssh")?;

    // macOS sometimes closes a connection that is on its way and that no process has open.
    // ssh closes its end of standard output after it has received the connection.
    let _ = rustix::io::read(stdout(), &mut [0]);
    Ok(())
}

/// Sends a file descriptor through a Unix socket.
fn pass(receiver: BorrowedFd, connection: BorrowedFd) -> Result<()> {
    let connections = [connection];
    let mut space = [MaybeUninit::uninit(); rustix::cmsg_space!(ScmRights(1))];
    let mut message = SendAncillaryBuffer::new(&mut space);
    message.push(SendAncillaryMessage::ScmRights(&connections));
    // At least one byte has to go with it.
    sendmsg(
        receiver,
        &[IoSlice::new(&[0])],
        &mut message,
        SendFlags::empty(),
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustix::net::{RecvAncillaryBuffer, RecvAncillaryMessage, RecvFlags, recvmsg};
    use std::io::{IoSliceMut, Read, Write};

    #[test]
    fn the_receiver_can_use_the_connection() {
        let (proxy, ssh) = UnixStream::pair().unwrap();
        let (connection, mut other_end) = UnixStream::pair().unwrap();
        pass(proxy.as_fd(), connection.as_fd()).unwrap();
        drop(connection);

        let mut space = [MaybeUninit::uninit(); rustix::cmsg_space!(ScmRights(1))];
        let mut message = RecvAncillaryBuffer::new(&mut space);
        recvmsg(
            &ssh,
            &mut [IoSliceMut::new(&mut [0])],
            &mut message,
            RecvFlags::empty(),
        )
        .unwrap();
        let Some(RecvAncillaryMessage::ScmRights(mut passed)) = message.drain().next() else {
            panic!("nothing received");
        };
        let mut passed = UnixStream::from(passed.next().unwrap());

        other_end.write_all(b"hi").unwrap();
        drop(other_end);
        let mut text = String::new();
        passed.read_to_string(&mut text).unwrap();
        assert_eq!(text, "hi");
    }
}

//! Helper that ssh runs to get a connection to a Unix socket.
//!
//! It opens the connection, passes it to ssh through standard output, and ends once ssh has it
//! (`ProxyUseFdpass` in ssh). A netcat that stays and copies the data is slower. Worse, it
//! waits forever when both directions are busy, because it does not read while it writes.

use std::{
    env,
    io::{IoSlice, Read, Write, stdout},
    mem::MaybeUninit,
    os::{
        fd::{AsFd, BorrowedFd},
        unix::net::UnixStream,
    },
};

use anyhow::{Context, Result, ensure};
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

/// More than an answer needs.
const LONGEST_ANSWER: usize = 100;

/// Sends a line, and reads the one that comes back. What follows is for ssh.
fn greet(connection: &mut UnixStream, greeting: &[u8]) -> Result<()> {
    connection.write_all(&[greeting, b"\n"].concat())?;
    let mut answer = Vec::new();
    while !answer.ends_with(b"\n") {
        ensure!(answer.len() < LONGEST_ANSWER, "its answer is too long");
        let mut byte = [0];
        connection.read_exact(&mut byte)?;
        answer.extend(byte);
    }
    ensure!(answer.starts_with(b"OK "), "it refuses the connection");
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
    use std::io::IoSliceMut;

    #[test]
    fn only_the_answer_to_the_greeting_is_read() {
        let (mut connection, mut other_end) = UnixStream::pair().unwrap();
        other_end.write_all(b"OK 5\nSSH-2.0").unwrap();
        greet(&mut connection, b"CONNECT 22").unwrap();
        let mut found = [0; 11];
        other_end.read_exact(&mut found).unwrap();
        assert_eq!(&found, b"CONNECT 22\n");
        drop(other_end);
        let mut rest = String::new();
        connection.read_to_string(&mut rest).unwrap();
        assert_eq!(rest, "SSH-2.0");

        for answer in ["SSH-2.0\n".into(), "OK\n".into(), "OK ".repeat(100)] {
            let (mut connection, mut other_end) = UnixStream::pair().unwrap();
            other_end.write_all(answer.as_bytes()).unwrap();
            assert!(greet(&mut connection, b"CONNECT 22").is_err(), "{answer}");
        }

        // Nobody listens.
        let (mut connection, other_end) = UnixStream::pair().unwrap();
        drop(other_end);
        assert!(greet(&mut connection, b"CONNECT 23").is_err());
    }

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

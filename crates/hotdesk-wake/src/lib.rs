//! Reads from a Unix socket in a way that always ends when another thread shuts the socket down.
//!
//! On macOS, a normal `read` that begins at the same moment as the `shutdown` sometimes never ends, even if the socket has a
//! timeout. It only wakes up once the other side has closed the connection. That affects only `read` and only Unix sockets.

use std::{
    io::{self, Read},
    os::unix::net::UnixStream,
};

use rustix::{
    event::{PollFd, PollFlags, Timespec, poll},
    io::Errno,
    net::{RecvFlags, recv},
};

/// Reads like the socket itself, also with its timeout.
#[derive(Debug, Clone, Copy)]
pub struct Wakeable<'a>(pub &'a UnixStream);

impl Read for Wakeable<'_> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        loop {
            // It must never wait here. If the socket is shut down after `poll`, this would be the same as `read`.
            match recv(self.0, &mut *buffer, RecvFlags::DONTWAIT) {
                Err(Errno::AGAIN) => self.wait()?,
                result => return Ok(result?.0),
            }
        }
    }
}

impl Wakeable<'_> {
    /// Returns when there is something to read, or the end.
    fn wait(self) -> io::Result<()> {
        let limit = self.0.read_timeout()?;
        let limit = limit.and_then(|limit| Timespec::try_from(limit).ok());
        loop {
            match poll(&mut [PollFd::new(self.0, PollFlags::IN)], limit.as_ref()) {
                // The system usually goes on with a normal `read` after a signal, so nobody expects this error.
                Err(Errno::INTR) => {}
                Ok(0) => return Err(Errno::AGAIN.into()),
                result => return Ok(result.map(drop)?),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        hint::spin_loop,
        io::{ErrorKind, Write},
        net::Shutdown,
        sync::mpsc::channel,
        thread::{scope, sleep},
        time::Duration,
    };

    #[test]
    fn everything_arrives_until_the_end() {
        let (stream, mut other) = UnixStream::pair().unwrap();
        let data: Vec<u8> = (0..1_000_000_u32).map(|n| n.to_le_bytes()[1]).collect();
        let mut received = Vec::new();
        scope(|scope| {
            scope.spawn(|| {
                sleep(Duration::from_millis(10));
                other.write_all(&data).unwrap();
                other.shutdown(Shutdown::Write).unwrap();
            });
            Wakeable(&stream).read_to_end(&mut received).unwrap();
        });
        assert_eq!(received, data);
    }

    #[test]
    fn the_timeout_of_the_socket_applies() {
        let (stream, mut other) = UnixStream::pair().unwrap();
        stream
            .set_read_timeout(Some(Duration::from_millis(10)))
            .unwrap();
        let error = Wakeable(&stream).read(&mut [0]).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::WouldBlock);
        other.write_all(b"a").unwrap();
        assert_eq!(Wakeable(&stream).read(&mut [0]).unwrap(), 1);
    }

    #[test]
    fn a_shutdown_at_any_moment_ends_it() {
        // With a normal `read`, about one in 2000 never ended.
        for pause in 0..10_000 {
            let (stream, other) = UnixStream::pair().unwrap();
            let (sender, ended) = channel();
            let result = scope(|scope| {
                scope.spawn(|| sender.send(Wakeable(&stream).read(&mut [0; 100])));
                for _ in 0..(pause % 3000) * 4 {
                    spin_loop();
                }
                stream.shutdown(Shutdown::Both).unwrap();
                let result = ended.recv_timeout(Duration::from_secs(10));
                // Otherwise, a failure would never end.
                drop(other);
                result
            });
            assert_eq!(result.unwrap().unwrap(), 0);
        }
    }
}

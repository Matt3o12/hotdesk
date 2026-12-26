//! Sockets that several sessions have at once, so that nobody else can take a port when one of the sessions ends

use std::{
    io,
    net::TcpListener,
    os::{
        fd::{AsFd, BorrowedFd, OwnedFd},
        unix::net::UnixStream,
    },
    time::Duration,
};

use rustix::{
    event::{PollFd, PollFlags, Timespec, poll},
    io::Errno,
};

/// The sockets of one port of the host. The port is free again when no session has them any more.
pub struct Shared {
    /// The session that has taken the port. Only this one can get it back later.
    pub owner_id: String,
    /// Ends when the session that has taken the port closes it, also if it crashes.
    pub owner: OwnedFd,
    pub listeners: Vec<TcpListener>,
    /// Nobody can connect to these. They only keep other programs away.
    pub reserved: Vec<OwnedFd>,
}

impl Shared {
    /// For another process, which needs these files and the number of listeners.
    pub fn send(&self) -> io::Result<(Vec<OwnedFd>, usize)> {
        let listeners = self.listeners.iter().map(AsFd::as_fd);
        let files = std::iter::once(self.owner.as_fd())
            .chain(listeners)
            .chain(self.reserved.iter().map(AsFd::as_fd));
        let files: io::Result<_> = files.map(|file| file.try_clone_to_owned()).collect();
        Ok((files?, self.listeners.len()))
    }

    /// The other side of [`send`](Self::send). Returns nothing if they do not belong together.
    pub fn receive(owner_id: String, mut files: Vec<OwnedFd>, listeners: usize) -> Option<Self> {
        if listeners == 0 || files.len() <= listeners {
            return None;
        }
        let reserved = files.split_off(listeners + 1);
        let mut files = files.into_iter();
        Some(Self {
            owner_id,
            owner: files.next()?,
            listeners: files.map(TcpListener::from).collect(),
            reserved,
        })
    }
}

/// Waits until one of these files has something to read or has ended, and says for each whether it does. Without a
/// `limit`, this can take forever.
pub fn wait(files: &[BorrowedFd], limit: Option<Duration>) -> io::Result<Vec<bool>> {
    let limit = limit.and_then(|limit| Timespec::try_from(limit).ok());
    let mut files: Vec<_> = files
        .iter()
        .map(|file| PollFd::from_borrowed_fd(*file, PollFlags::IN))
        .collect();
    loop {
        match poll(&mut files, limit.as_ref()) {
            Err(Errno::INTR) => {}
            result => {
                result?;
                return Ok(files.iter().map(|f| !f.revents().is_empty()).collect());
            }
        }
    }
}

/// Whether the other end is closed, at the latest after this time
pub fn has_ended(end: &OwnedFd, limit: Duration) -> bool {
    wait(&[end.as_fd()], Some(limit)).is_ok_and(|ready| ready.contains(&true))
}

/// Two ends. Closing the first one ends the second one.
pub fn end() -> io::Result<(OwnedFd, OwnedFd)> {
    let (ours, theirs) = UnixStream::pair()?;
    Ok((ours.into(), theirs.into()))
}

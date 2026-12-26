use std::{
    io::{self, ErrorKind},
    net::{Shutdown, TcpStream},
    os::unix::net::UnixStream,
    sync::{
        Arc, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use socket2::SockRef;

/// Ends one connection from another thread, see [`pass_on_until`](crate::pass_on_until). All clones belong
/// to the same connection. They can be kept for as long as you like, and do not keep it open.
#[derive(Clone, Default)]
pub struct Breaker(Arc<State>);

#[derive(Default)]
struct State {
    /// Copies, as long as the connection is passed on.
    streams: Mutex<Option<(TcpStream, UnixStream)>>,
    is_broken: AtomicBool,
    /// The peer got everything, and a normal end after it.
    peer_has_all: AtomicBool,
}

impl Breaker {
    /// Ends the connection soon, in both directions. It does not look like a normal end on either side.
    ///
    /// Does not wait for it. If the connection has not started yet, it ends as soon as it does. If it has
    /// already ended, nothing happens.
    pub fn break_off(&self) {
        let streams = self.streams();
        self.0.is_broken.store(true, Ordering::Relaxed);
        if let Some((peer, tunnel)) = &*streams {
            self.cut(peer, tunnel);
        }
    }

    /// Lets [`break_off`](Self::break_off) reach these streams, until the result is dropped. The peer only
    /// sees a reset when there is no copy any more.
    pub(crate) fn watch(&self, peer: &TcpStream, tunnel: &UnixStream) -> io::Result<Watch<'_>> {
        let mut streams = self.streams();
        if self.is_broken() {
            return Err(ErrorKind::ConnectionAborted.into());
        }
        *streams = Some((peer.try_clone()?, tunnel.try_clone()?));
        Ok(Watch(self))
    }

    /// Ends both directions, without knowing what has become of the other side. If the peer already has the
    /// end, a reset could only take away what it has not read yet.
    pub(crate) fn cut(&self, peer: &TcpStream, tunnel: &UnixStream) {
        if self.0.peer_has_all.load(Ordering::Relaxed) {
            self.stop_reading(peer);
        } else {
            self.break_peer(peer);
        }
        let _ = tunnel.shutdown(Shutdown::Both);
    }

    /// Lets both directions of the peer end. It must not look like a normal end, so there is a reset as
    /// soon as the connection is closed.
    pub(crate) fn break_peer(&self, peer: &TcpStream) {
        // This fails if the connection is already broken.
        let _ = SockRef::from(peer).set_linger(Some(Duration::ZERO));
        self.stop_reading(peer);
    }

    /// Wakes the thread that reads. The peer does not notice it.
    fn stop_reading(&self, peer: &TcpStream) {
        self.0.is_broken.store(true, Ordering::Relaxed);
        let _ = peer.shutdown(Shutdown::Read);
    }

    pub(crate) fn is_broken(&self) -> bool {
        self.0.is_broken.load(Ordering::Relaxed)
    }

    pub(crate) fn peer_has_all(&self) {
        self.0.peer_has_all.store(true, Ordering::Relaxed);
    }

    fn streams(&self) -> MutexGuard<'_, Option<(TcpStream, UnixStream)>> {
        self.0
            .streams
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }
}

pub(crate) struct Watch<'a>(&'a Breaker);

impl Drop for Watch<'_> {
    fn drop(&mut self) {
        *self.0.streams() = None;
    }
}

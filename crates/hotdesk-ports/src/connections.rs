//! Ends connections so that the client notices it.
//!
//! It has to see a reset, because half an answer must not look like a whole one. But macOS loses a reset that arrives while
//! data is still on the way to a client that reads slowly, and the client then waits forever. So the data has to arrive
//! first. A client that does not read at all cannot be helped, and nobody waits for it for long.

use std::{
    net::{Shutdown, TcpStream},
    sync::{Arc, Mutex, MutexGuard, PoisonError, Weak},
    thread::sleep,
    time::{Duration, Instant},
};

use hotdesk_chunks::Breaker;
use socket2::SockRef;

/// How long a client may take nothing before we give up
const MAX_STUCK: Duration = Duration::from_millis(200);

/// How long a client may take in total
const MAX_WAIT: Duration = Duration::from_secs(1);

const PAUSE: Duration = Duration::from_millis(2);

/// When this is dropped, and all copies of the client, it is closed.
pub struct Connection {
    /// Nothing after the port was closed, or if the connection belongs somewhere else now
    client: Mutex<Option<Arc<TcpStream>>>,
    pub breaker: Breaker,
}

impl Connection {
    /// Returns nothing if the port was closed in the meantime. As long as nobody has asked for the client, closing the
    /// port closes the connection at once, whatever its thread is waiting for.
    pub fn client(&self) -> Option<Arc<TcpStream>> {
        self.lock().clone()
    }

    /// Afterwards, closing the port does not end this connection any more.
    pub fn release(&self) -> Option<Arc<TcpStream>> {
        self.lock().take()
    }

    pub fn is_over(&self) -> bool {
        self.lock().is_none()
    }

    fn lock(&self) -> MutexGuard<'_, Option<Arc<TcpStream>>> {
        self.client.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Call this before the connection is closed.
pub fn before_close(client: &TcpStream) {
    let linger = SockRef::from(client).linger();
    // After a normal end, the system sends the rest by itself.
    if matches!(linger, Ok(Some(Duration::ZERO))) {
        wait(|| match unconfirmed(client) {
            0 => None,
            rest => Some(rest),
        });
    }
}

/// The open connections of one port. Does not keep them open.
pub struct Connections {
    /// Nothing after the port was closed
    open: Mutex<Option<Vec<Weak<Connection>>>>,
    accepts: Mutex<bool>,
}

impl Default for Connections {
    fn default() -> Self {
        Self {
            open: Mutex::new(Some(Vec::new())),
            accepts: Mutex::new(true),
        }
    }
}

impl Connections {
    /// Runs this, which accepts a connection, unless the port is already closing.
    pub fn accept<T>(&self, accept: impl FnOnce() -> T) -> Option<T> {
        let accepts = self.accepts.lock().unwrap_or_else(PoisonError::into_inner);
        accepts.then(accept)
    }

    /// Accepts no further ones. Afterwards, everybody knows about those that were accepted before.
    pub fn stop_accepting(&self) {
        *self.accepts.lock().unwrap_or_else(PoisonError::into_inner) = false;
    }

    /// Returns nothing if the port is already closed.
    pub fn add(&self, client: Arc<TcpStream>) -> Option<Arc<Connection>> {
        let mut open = self.open.lock().unwrap_or_else(PoisonError::into_inner);
        let open = open.as_mut()?;
        open.retain(|connection| connection.strong_count() > 0);
        let connection = Arc::new(Connection {
            client: Mutex::new(Some(client)),
            breaker: Breaker::default(),
        });
        open.push(Arc::downgrade(&connection));
        Some(connection)
    }

    /// Breaks off all of them, and does not wait for it. Returns the clients, which can still be open for a
    /// moment.
    pub fn end(&self) -> Vec<Weak<TcpStream>> {
        let open = self
            .open
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        let open = open.unwrap_or_default();
        let mut clients = Vec::new();
        for connection in open.iter().filter_map(Weak::upgrade) {
            connection.breaker.break_off();
            if let Some(client) = connection.release() {
                // Wakes whoever still waits for the first request.
                let _ = client.shutdown(Shutdown::Read);
                clients.push(Arc::downgrade(&client));
            }
        }
        clients
    }
}

/// Waits a short time until these are closed. Without it, the end of the process would close them too early.
pub fn wait_until_closed(clients: &[Weak<TcpStream>]) {
    if cfg!(target_os = "macos") {
        wait(|| {
            let open = clients.iter().filter_map(Weak::upgrade);
            let rests: Vec<_> = open.map(|client| unconfirmed(&client)).collect();
            (!rests.is_empty()).then_some(rests)
        });
    }
}

/// Until nothing is left, or it does not change any more
fn wait<T: PartialEq>(rest: impl Fn() -> Option<T>) {
    let start = Instant::now();
    let mut last = None;
    let mut since = start;
    while let Some(rest) = rest() {
        if last.as_ref() != Some(&rest) {
            last = Some(rest);
            since = Instant::now();
        }
        if since.elapsed() > MAX_STUCK || start.elapsed() > MAX_WAIT {
            return;
        }
        sleep(PAUSE);
    }
}

/// The number of bytes that the client's system has not confirmed yet
#[cfg(target_os = "macos")]
#[allow(unsafe_code, reason = "no safe interface has this option")]
fn unconfirmed(client: &TcpStream) -> libc::c_int {
    use std::os::fd::AsRawFd;

    let mut bytes: libc::c_int = 0;
    let mut length = libc::socklen_t::try_from(size_of_val(&bytes)).unwrap_or_default();
    // SAFETY: The file is open as long as `client` is there. The system writes at most `length` bytes, and `bytes` has as
    // many.
    let result = unsafe {
        libc::getsockopt(
            client.as_raw_fd(),
            libc::SOL_SOCKET,
            libc::SO_NWRITE,
            (&raw mut bytes).cast(),
            &raw mut length,
        )
    };
    // It fails if the connection is gone.
    if result == 0 { bytes } else { 0 }
}

/// Linux does not lose a reset.
#[cfg(not(target_os = "macos"))]
fn unconfirmed(_client: &TcpStream) -> i32 {
    0
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{sync::mpsc::channel, thread::spawn};

    #[test]
    fn closing_waits_until_an_accepted_connection_is_known() {
        let connections = Arc::new(Connections::default());
        let (sender, accepted) = channel();
        let theirs = Arc::clone(&connections);
        let known = Arc::new(Mutex::new(false));
        let is_known = Arc::clone(&known);
        let thread = spawn(move || {
            theirs.accept(|| {
                sender.send(()).unwrap();
                sleep(Duration::from_millis(50));
                *is_known.lock().unwrap() = true;
            })
        });
        accepted.recv().unwrap();
        connections.stop_accepting();
        assert!(*known.lock().unwrap());
        assert!(thread.join().unwrap().is_some());
        assert!(connections.accept(|| ()).is_none());
    }
}

//! Ends connections so that the client notices it.
//!
//! It has to see a reset, because half an answer must not look like a whole one. But macOS loses a reset that arrives while
//! data is still on the way to a client that reads slowly, and the client then waits forever. So the data has to arrive
//! first. A client that does not read at all cannot be helped, and nobody waits for it for long.

use std::{
    net::TcpStream,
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
    /// Nothing after the connection was ended
    client: Mutex<Option<Arc<TcpStream>>>,
    pub breaker: Breaker,
}

impl Connection {
    /// Returns nothing if the connection was ended in the meantime. As long as nobody has asked for the client, ending it
    /// closes it at once, whatever its thread is waiting for.
    pub fn client(&self) -> Option<Arc<TcpStream>> {
        self.lock().clone()
    }

    /// Breaks it off, and does not wait for it. Returns the client, which can still be open for a moment.
    fn end(&self) -> Option<Weak<TcpStream>> {
        self.breaker.break_off();
        self.lock().take().map(|client| Arc::downgrade(&client))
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
#[derive(Default)]
pub struct Connections(Mutex<Vec<Weak<Connection>>>);

impl Connections {
    fn lock(&self) -> MutexGuard<'_, Vec<Weak<Connection>>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn add(&self, client: TcpStream) -> Arc<Connection> {
        let connection = Arc::new(Connection {
            client: Mutex::new(Some(Arc::new(client))),
            breaker: Breaker::default(),
        });
        let mut open = self.lock();
        open.retain(|connection| connection.strong_count() > 0);
        open.push(Arc::downgrade(&connection));
        connection
    }

    /// Breaks off all of them, and does not wait for it. Returns the clients, which can still be open for a moment. Nobody
    /// may add further ones.
    pub fn end(&self) -> Vec<Weak<TcpStream>> {
        let open = std::mem::take(&mut *self.lock());
        let open = open.iter().filter_map(Weak::upgrade);
        open.filter_map(|connection| connection.end()).collect()
    }
}

/// Waits a short time until these are closed. Without it, the end of the process would close them too early, and maybe like
/// after a normal end.
pub fn wait_until_closed(clients: &[Weak<TcpStream>]) {
    wait(|| {
        let open = clients.iter().filter_map(Weak::upgrade);
        let rests: Vec<_> = open.map(|client| unconfirmed(&client)).collect();
        (!rests.is_empty()).then_some(rests)
    });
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

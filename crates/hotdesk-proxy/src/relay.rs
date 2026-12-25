//! Copies data between the two sides of a connection.

use std::{
    io::{self, ErrorKind, Read, Write},
    net::{Shutdown, TcpStream},
    os::unix::net::UnixStream,
    sync::atomic::{AtomicBool, AtomicUsize, Ordering},
    thread::{Builder, scope},
    time::{Duration, Instant},
};

use crate::STACK;

const BUFFER: usize = 64 << 10;

/// How often a side that sends nothing is looked at.
pub const TICK: Duration = Duration::from_secs(60);

/// How long one side may still be silent after the other has finished, in ticks. Without a limit, a
/// client that is gone could leave its connection behind for good.
const MAX_SILENT_TICKS: u32 = 30;

/// How long the rest of an answer may stand still on its way to a client whose data no longer arrives.
const GRACE: Duration = Duration::from_secs(if cfg!(test) { 2 } else { 10 });

/// What each direction knows about the other.
#[derive(Default)]
struct State {
    /// One of the two directions has ended.
    is_half_closed: AtomicBool,
    /// The server is gone, or nothing more can be passed on to the client.
    has_failed: AtomicBool,
    /// Changes whenever the client has taken something.
    downloaded: AtomicUsize,
}

/// Returns when both sides have finished. As long as none has, they can be silent forever. What the
/// client sends is read from `input`.
pub fn relay(
    client: &UnixStream,
    mut input: impl Read + Send,
    server: &TcpStream,
) -> io::Result<()> {
    client.set_read_timeout(Some(TICK))?;
    server.set_read_timeout(Some(TICK))?;
    let state = State::default();
    let upload = || {
        let end = || server.shutdown(Shutdown::Write);
        if copy(&mut input, server, end, &state, || {}).is_ok() {
            return;
        }
        state.is_half_closed.store(true, Ordering::Relaxed);
        if !discard(client, input, &state) {
            let _ = client.shutdown(Shutdown::Both);
            let _ = server.shutdown(Shutdown::Both);
        }
    };
    let download = || {
        let end = || client.shutdown(Shutdown::Write);
        let count = || {
            state.downloaded.fetch_add(1, Ordering::Relaxed);
        };
        if copy(server, client, end, &state, count).is_err() {
            // The client may still have to read what was passed on, so the upload closes its side.
            state.has_failed.store(true, Ordering::Relaxed);
            let _ = client.shutdown(Shutdown::Write);
            let _ = server.shutdown(Shutdown::Both);
        }
    };
    scope(|scope| {
        Builder::new()
            .stack_size(STACK)
            .spawn_scoped(scope, upload)?;
        download();
        Ok(())
    })
}

/// Ends a connection after the last answer. If something from the client were still unread, Linux would
/// drop the answer.
pub fn finish(client: &UnixStream, input: impl Read) -> io::Result<()> {
    client.shutdown(Shutdown::Write)?;
    discard(client, input, &State::default());
    Ok(())
}

/// Reads what the server does not want any more, and returns whether the client has finished.
///
/// A server can answer and close the connection before it has received everything. The client gets
/// this answer even if it first sends the rest. With an error instead, the programs between the client
/// and this one would drop what is still on its way. But a client that only sends has to learn at some
/// point that nobody listens.
fn discard(client: &UnixStream, mut input: impl Read, state: &State) -> bool {
    if client.set_read_timeout(Some(GRACE / 10)).is_err() {
        return false;
    }
    let mut buffer = vec![0; BUFFER];
    let mut downloaded = state.downloaded.load(Ordering::Relaxed);
    let mut since = Instant::now();
    while since.elapsed() < GRACE {
        match input.read(&mut buffer) {
            Ok(0) => return true,
            Ok(_) => {}
            Err(error) if is_temporary(&error) => {}
            Err(_) => return false,
        }
        let now = state.downloaded.load(Ordering::Relaxed);
        if now != downloaded {
            downloaded = now;
            since = Instant::now();
        }
    }
    false
}

/// Nothing has arrived in time. Unix has two names for it.
fn is_timeout(error: &io::Error) -> bool {
    matches!(error.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut)
}

fn is_temporary(error: &io::Error) -> bool {
    is_timeout(error) || error.kind() == ErrorKind::Interrupted
}

/// Copies until one side has finished sending, and tells the other with `end`. Calls `passed_on` after
/// each part.
fn copy(
    mut from: impl Read,
    mut to: impl Write,
    end: impl Fn() -> io::Result<()>,
    state: &State,
    passed_on: impl Fn(),
) -> io::Result<()> {
    let mut buffer = vec![0; BUFFER];
    let mut silent_ticks = 0;
    loop {
        match from.read(&mut buffer) {
            Ok(0) => break,
            Ok(length) => {
                to.write_all(buffer.get(..length).unwrap_or_default())?;
                passed_on();
                silent_ticks = 0;
            }
            Err(error) if is_timeout(&error) => {
                if state.has_failed.load(Ordering::Relaxed) {
                    return Err(error);
                }
                if state.is_half_closed.load(Ordering::Relaxed) {
                    silent_ticks += 1;
                    if silent_ticks >= MAX_SILENT_TICKS {
                        return Err(error);
                    }
                }
            }
            Err(error) if is_temporary(&error) => {}
            Err(error) => return Err(error),
        }
    }
    state.is_half_closed.store(true, Ordering::Relaxed);
    end()
}

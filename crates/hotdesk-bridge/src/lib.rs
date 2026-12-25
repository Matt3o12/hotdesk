//! Passes on connections of programs in the VM to the proxy on the host.
//!
//! What the programs send goes to the host in chunks, see [`hotdesk_chunks`]. Every connection has
//! threads of its own, so one that is slow, broken or even panics does not affect the others. It also has
//! one for each direction, because both can be busy at the same time.

use std::{
    io::{self, ErrorKind, Read, Write},
    net::{Shutdown, TcpListener, TcpStream},
    os::unix::net::UnixStream,
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc::{Sender, channel},
    },
    thread::{Builder, scope, sleep},
    time::Duration,
};

use hotdesk_chunks::Writer;

/// How long each side is waited for before looking at the other.
const TICK: Duration = Duration::from_secs(60);

/// How long one side may still be silent after the other has finished, in ticks. Without a limit, a
/// program that never closes a connection would keep its place. It is longer than that of the host, which
/// ends most of them.
const MAX_SILENT_TICKS: u32 = 35;

#[derive(Clone, Copy)]
struct Limits {
    /// Further ones wait until another has ended.
    connections: usize,
    tick: Duration,
}

/// A packet of vsock has at most 64 KB, and the length of the chunk has to fit in too. Otherwise, each
/// chunk needs a second packet for a few bytes.
const BUFFER: usize = (64 << 10) - 4;

/// Buffers are not on the stack.
const STACK: usize = 128 << 10;

/// Never returns. `connect` opens a connection to the host, over whatever kind of socket.
pub fn serve(listener: &TcpListener, connect: impl Fn() -> io::Result<UnixStream> + Sync) {
    let limits = Limits {
        // The host accepts 1000 at once.
        connections: 900,
        tick: TICK,
    };
    serve_with(listener, &connect, limits);
}

fn serve_with(
    listener: &TcpListener,
    connect: &(impl Fn() -> io::Result<UnixStream> + Sync),
    limits: Limits,
) {
    let (free, places) = channel();
    for _ in 0..limits.connections {
        let _ = free.send(());
    }
    scope(|scope| {
        loop {
            // Never fails, because there is always the sender above.
            let _ = places.recv();
            let place = Place(free.clone());
            match listener.accept() {
                Ok((program, _)) => {
                    // If there cannot be another thread, this closes the connection.
                    let _ = Builder::new()
                        .stack_size(STACK)
                        .spawn_scoped(scope, move || {
                            let _place = place;
                            // The program only learns that the connection is closed.
                            let _ =
                                connect().and_then(|host| pass_on(&program, &host, limits.tick));
                        });
                }
                // Probably, there are too many open files.
                Err(_) => sleep(Duration::from_millis(100)),
            }
        }
    });
}

/// Is free again when it is dropped, also after a panic.
struct Place(Sender<()>);

impl Drop for Place {
    fn drop(&mut self) {
        let _ = self.0.send(());
    }
}

/// Returns when both sides have finished. As long as none has, they can be silent forever.
fn pass_on(program: &TcpStream, host: &UnixStream, tick: Duration) -> io::Result<()> {
    program.set_read_timeout(Some(tick))?;
    host.set_read_timeout(Some(tick))?;
    let one_has_ended = AtomicBool::new(false);
    let upload = || {
        let cut = Cut { program, host };
        let mut chunks = Writer::new(host);
        // The connection to the host stays open after the end, because it may still answer.
        if copy(program, &mut chunks, &one_has_ended).is_ok() && chunks.finish().is_ok() {
            cut.cancel();
        }
    };
    let download = || {
        let cut = Cut { program, host };
        if copy(host, program, &one_has_ended).is_ok() && program.shutdown(Shutdown::Write).is_ok()
        {
            cut.cancel();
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

/// Ends both directions when it is dropped, also after a panic. Otherwise, the other direction could wait
/// forever for a side that is gone.
struct Cut<'a> {
    program: &'a TcpStream,
    host: &'a UnixStream,
}

impl Cut<'_> {
    fn cancel(self) {
        std::mem::forget(self);
    }
}

impl Drop for Cut<'_> {
    fn drop(&mut self) {
        let _ = self.program.shutdown(Shutdown::Both);
        let _ = self.host.shutdown(Shutdown::Both);
    }
}

/// Copies until one side has finished sending. Fails if nothing more can be written, or if there was only
/// silence for too long after the other direction has ended.
fn copy(mut from: impl Read, mut to: impl Write, one_has_ended: &AtomicBool) -> io::Result<()> {
    let mut buffer = vec![0; BUFFER];
    let mut silent_ticks = 0;
    loop {
        match from.read(&mut buffer) {
            Ok(0) => break,
            Ok(length) => {
                to.write_all(buffer.get(..length).unwrap_or_default())?;
                silent_ticks = 0;
            }
            // Nothing has arrived in time. Unix has two names for it.
            Err(error) if matches!(error.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {
                if one_has_ended.load(Ordering::Relaxed) {
                    silent_ticks += 1;
                    if silent_ticks >= MAX_SILENT_TICKS {
                        return Err(error);
                    }
                }
            }
            Err(error) if error.kind() == ErrorKind::Interrupted => {}
            // A connection that breaks looks like one that ended.
            Err(_) => break,
        }
    }
    one_has_ended.store(true, Ordering::Relaxed);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use hotdesk_chunks::Reader;
    use std::{
        net::SocketAddr,
        sync::{Mutex, PoisonError, mpsc::Receiver},
        thread,
        time::Instant,
    };

    fn limits(connections: usize) -> Limits {
        Limits {
            connections,
            tick: TICK,
        }
    }

    /// A bridge, and the connections that it opens to the host.
    fn bridge(limits: Limits) -> (SocketAddr, Receiver<UnixStream>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let (sender, hosts) = channel();
        thread::spawn(move || {
            let connect = || {
                let (host, other_end) = UnixStream::pair()?;
                sender.send(other_end).unwrap();
                Ok(host)
            };
            serve_with(&listener, &connect, limits);
        });
        (address, hosts)
    }

    fn read_all(mut stream: impl Read) -> Vec<u8> {
        let mut data = Vec::new();
        stream.read_to_end(&mut data).unwrap();
        data
    }

    #[test]
    fn both_directions_can_be_busy_and_end_on_their_own() {
        let (address, hosts) = bridge(limits(10));
        let mut program = TcpStream::connect(address).unwrap();
        let mut host = hosts.recv().unwrap();
        // More than fits into any buffer, before anybody reads
        let data: Vec<u8> = (0..=250).cycle().take(20_000_000).collect();
        thread::scope(|scope| {
            scope.spawn(|| {
                host.write_all(&data).unwrap();
                assert!(read_all(Reader::new(&host)).iter().eq(&data));
                // The program still gets something after it has finished.
                (&host).write_all(b"answer").unwrap();
                host.shutdown(Shutdown::Write).unwrap();
            });
            let mut received = vec![0; data.len()];
            (&program).read_exact(&mut received).unwrap();
            assert!(received.iter().eq(&data));
            program.write_all(&data).unwrap();
            program.shutdown(Shutdown::Write).unwrap();
            assert_eq!(read_all(&program), b"answer");
        });
        assert_eq!(read_all(&host), b"");
    }

    #[test]
    fn a_side_that_is_gone_ends_the_connection() {
        let (address, hosts) = bridge(limits(10));
        let mut program = TcpStream::connect(address).unwrap();
        drop(hosts.recv().unwrap());
        assert_eq!(read_all(&program), b"");
        while program.write_all(&[0; 1000]).is_ok() {
            sleep(Duration::from_millis(1));
        }

        drop(TcpStream::connect(address).unwrap());
        let mut host = hosts.recv().unwrap();
        while host.write_all(&[0; 1000]).is_ok() {
            sleep(Duration::from_millis(1));
        }
    }

    #[test]
    fn further_connections_wait_for_a_free_place() {
        let (address, hosts) = bridge(limits(1));
        let first = TcpStream::connect(address).unwrap();
        let first_host = hosts.recv().unwrap();
        let mut second = TcpStream::connect(address).unwrap();
        second.write_all(b"early").unwrap();
        second.shutdown(Shutdown::Write).unwrap();
        let wait = Duration::from_millis(50);
        assert!(hosts.recv_timeout(wait).is_err());
        drop((first, first_host));
        assert_eq!(read_all(Reader::new(hosts.recv().unwrap())), b"early");
    }

    #[test]
    fn silence_only_ends_a_connection_after_one_side_has_finished() {
        let tick = Duration::from_millis(5);
        let (address, hosts) = bridge(Limits {
            connections: 1,
            tick,
        });
        let silence = tick * MAX_SILENT_TICKS;
        let program = TcpStream::connect(address).unwrap();
        let mut host = hosts.recv().unwrap();
        sleep(silence * 2);
        host.write_all(b"still there").unwrap();
        host.shutdown(Shutdown::Write).unwrap();
        assert_eq!(read_all(&program), b"still there");
        // The program neither sends nor closes, but the next one gets its place.
        let begin = Instant::now();
        let _next = TcpStream::connect(address).unwrap();
        hosts.recv().unwrap();
        assert!(begin.elapsed() > silence / 2);
        // Nothing says that everything has arrived.
        assert_eq!(read_all(&host), b"");
    }

    #[test]
    fn a_host_that_does_not_answer_or_a_panic_only_concern_one_connection() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let (sender, calls) = channel();
        thread::spawn(move || {
            let calls = Mutex::new(calls);
            let connect = || {
                let answer: Option<io::Result<UnixStream>> = calls
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .recv()
                    .unwrap();
                answer.expect("expected by this test")
            };
            serve_with(&listener, &connect, limits(1));
        });
        sender
            .send(Some(Err(ErrorKind::ConnectionReset.into())))
            .unwrap();
        assert_eq!(read_all(TcpStream::connect(address).unwrap()), b"");
        sender.send(None).unwrap();
        assert_eq!(read_all(TcpStream::connect(address).unwrap()), b"");
        let (host, other_end) = UnixStream::pair().unwrap();
        sender.send(Some(Ok(host))).unwrap();
        let program = TcpStream::connect(address).unwrap();
        (&other_end).write_all(b"works").unwrap();
        other_end.shutdown(Shutdown::Write).unwrap();
        assert_eq!(read_all(program), b"works");
    }
}

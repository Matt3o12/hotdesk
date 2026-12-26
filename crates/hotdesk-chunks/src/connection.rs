//! One connection. Two threads for each, because both directions can be busy at the same time.

use std::{
    io::{self, BufRead, ErrorKind, Read, Write},
    net::{Shutdown, TcpStream},
    os::unix::net::UnixStream,
    sync::{
        atomic::{AtomicBool, AtomicUsize, Ordering},
        mpsc::{Receiver, Sender, channel},
    },
    thread::{Builder, scope, sleep},
    time::{Duration, Instant},
};

use crate::{
    breaker::Breaker,
    chunks::{MAX_DATA, Reader, Writer},
};

/// Enough for a thread that calls [`pass_on`]. Buffers are not on the stack.
pub const STACK: usize = 128 << 10;

/// How long one side may still be silent after the other has finished, in ticks. Without a limit, a
/// program that never closes a connection would keep it for good.
const MAX_SILENT_TICKS: u32 = 30;

#[derive(Clone, Copy)]
struct Limits {
    /// How long each side is waited for before looking at the other.
    tick: Duration,
    /// How long the other side may take to notice that nobody wants its data.
    grace: Duration,
    /// How long the peer has at least to read the last data before a reset.
    reading: Duration,
    /// Size of the stack of the second thread.
    stack: usize,
}

const LIMITS: Limits = Limits {
    tick: Duration::from_secs(60),
    grace: Duration::from_secs(10),
    reading: Duration::from_millis(200),
    stack: STACK,
};

/// Passes on everything between a program or server, and the other side of the tunnel, which does the
/// same. Returns when the connection has ended in both directions and everything has arrived. As long as
/// neither has ended, both can be silent forever.
///
/// The tunnel may have been used before. Whatever was read from it has to come from `chunks`, which may
/// still have more in its buffer, or without any buffer.
///
/// If the connection breaks on one side, it is reset on the other one. For this, the caller has to close
/// `peer` and all copies of it afterwards. To end a connection early, there is [`pass_on_until`].
pub fn pass_on(
    peer: &TcpStream,
    tunnel: &UnixStream,
    chunks: Reader<&UnixStream>,
) -> io::Result<()> {
    pass_on_with(peer, tunnel, chunks, &Breaker::default(), LIMITS)
}

/// Like [`pass_on`], but another thread can end the connection with the [`Breaker`]. In the meantime, there
/// is a copy of both streams, so this needs two more open files.
pub fn pass_on_until(
    peer: &TcpStream,
    tunnel: &UnixStream,
    chunks: Reader<&UnixStream>,
    breaker: &Breaker,
) -> io::Result<()> {
    let _watch = breaker
        .watch(peer, tunnel)
        .inspect_err(|_| breaker.cut(peer, tunnel))?;
    pass_on_with(peer, tunnel, chunks, breaker, LIMITS)
}

fn pass_on_with(
    peer: &TcpStream,
    tunnel: &UnixStream,
    chunks: Reader<&UnixStream>,
    breaker: &Breaker,
    limits: Limits,
) -> io::Result<()> {
    // On macOS, these fail if a stream has already ended. There may still be something to read, and
    // without having to wait for it.
    let _ = peer.set_read_timeout(Some(limits.tick));
    // Only to notice when the connection breaks in the meantime.
    let _ = peer.set_write_timeout(Some(limits.grace / 10));
    let _ = tunnel.set_read_timeout(Some(limits.tick));
    // Otherwise, a small rest waits until the peer has confirmed what came before, and is lost if there
    // is a reset in the meantime.
    let _ = peer.set_nodelay(true);
    let connection = &Connection {
        peer,
        tunnel,
        breaker,
        limits,
        has_sent_all: AtomicBool::new(false),
        has_received_all: AtomicBool::new(false),
        sent: AtomicUsize::new(0),
    };
    let (result, was_delivered) = channel();
    let upload = move || connection.or_cut(|| connection.send(&was_delivered));
    let both = || {
        scope(|scope| {
            let upload = Builder::new()
                .stack_size(limits.stack)
                .spawn_scoped(scope, upload)?;
            let download = connection.or_cut(|| connection.receive(chunks, result));
            let upload = upload
                .join()
                .unwrap_or_else(|_| Err(io::Error::other("a thread has panicked")));
            download.and(upload)
        })
    };
    // Once more, in case there cannot be another thread
    connection.or_cut(both)
}

/// Ends a tunnel that leads nowhere, after an answer that says why. The answer still arrives.
pub fn refuse(tunnel: &UnixStream, mut chunks: Reader<&UnixStream>) -> io::Result<()> {
    Writer::new(tunnel).end()?;
    // The other side may still be sending. If its data stayed unread, Linux would drop the answer.
    discard(tunnel, &mut chunks, LIMITS.grace, || 0)?;
    tunnel.shutdown(Shutdown::Write)?;
    chunks.wait_until_closed()
}

/// What both directions know. "Sent" is what goes from the peer into the tunnel.
struct Connection<'a> {
    peer: &'a TcpStream,
    tunnel: &'a UnixStream,
    /// If it is broken, the peer has to see a reset.
    breaker: &'a Breaker,
    limits: Limits,
    has_sent_all: AtomicBool,
    has_received_all: AtomicBool,
    /// Changes whenever the tunnel has taken something.
    sent: AtomicUsize,
}

impl Connection<'_> {
    /// Ends both directions if one fails, also after a panic. Otherwise, the other direction could wait
    /// forever for a side that is gone.
    fn or_cut(&self, direction: impl FnOnce() -> io::Result<()>) -> io::Result<()> {
        struct Cut<'a>(&'a Connection<'a>);

        impl Drop for Cut<'_> {
            fn drop(&mut self) {
                self.0.breaker.cut(self.0.peer, self.0.tunnel);
            }
        }

        let cut = Cut(self);
        direction()?;
        std::mem::forget(cut);
        Ok(())
    }

    /// Fails if the tunnel is broken, or silent for too long.
    fn send(&self, was_delivered: &Receiver<bool>) -> io::Result<()> {
        let mut chunks = Writer::new(self.tunnel);
        let is_complete = self.copy_from_peer(&mut chunks)?;
        self.has_sent_all.store(true, Ordering::Relaxed);
        if is_complete {
            chunks.end()?;
            // If the peer takes nothing more, the other side has to learn it.
            match was_delivered.recv() {
                Ok(true) => {}
                Ok(false) => chunks.break_off()?,
                // The other direction has failed.
                Err(_) => return Ok(()),
            }
        } else {
            chunks.break_off()?;
        }
        // The other side has read everything that matters, so it may close the tunnel now.
        self.tunnel.shutdown(Shutdown::Write)
    }

    /// Returns whether the peer has finished normally.
    fn copy_from_peer(&self, chunks: &mut impl Write) -> io::Result<bool> {
        let mut peer = self.peer;
        let mut buffer = vec![0; MAX_DATA];
        let mut silence = Silence::default();
        loop {
            let result = peer.read(&mut buffer);
            // Linux still returns what arrives afterwards, but the peer may never learn that there is room
            // again. What stays unread is answered with a reset.
            if self.breaker.is_broken() {
                return Ok(false);
            }
            match result {
                Ok(0) => return Ok(true),
                Ok(length) => {
                    chunks.write_all(buffer.get(..length).unwrap_or_default())?;
                    self.sent.fetch_add(1, Ordering::Relaxed);
                    silence = Silence::default();
                }
                Err(error) if is_temporary(&error) => {
                    silence.check(error, &self.has_received_all)?;
                }
                Err(_) => return Ok(false),
            }
        }
    }

    /// Fails if the tunnel is broken, or silent for too long.
    fn receive(&self, mut chunks: Reader<&UnixStream>, result: Sender<bool>) -> io::Result<()> {
        let mut last_data = None;
        let is_delivered = self.copy_to_peer(&mut chunks, &mut last_data)?;
        self.has_received_all.store(true, Ordering::Relaxed);
        // The other direction may have failed.
        let _ = result.send(is_delivered);
        drop(result);
        if !is_delivered {
            // The other side cannot listen to us as long as it is stuck in sending.
            let progress = || self.sent.load(Ordering::Relaxed);
            discard(self.tunnel, &mut chunks, self.limits.grace, progress)?;
            let _ = self.tunnel.set_read_timeout(Some(self.limits.tick));
        }
        if chunks.is_broken() {
            self.break_peer_after(last_data);
        }
        let mut silence = Silence::default();
        loop {
            match chunks.wait_until_closed() {
                Ok(()) if self.has_sent_all.load(Ordering::Relaxed) || self.breaker.is_broken() => {
                    return Ok(());
                }
                // It was closed while we were sending.
                Ok(()) => return Err(ErrorKind::UnexpectedEof.into()),
                Err(_) if chunks.is_broken() => self.break_peer_after(last_data),
                Err(error) if is_temporary(&error) => silence.check(error, &self.has_sent_all)?,
                Err(error) => return Err(error),
            }
        }
    }

    /// Passes on a reset, but not right after data. A reset throws away what is still on the way. And
    /// programs that pass on both directions themselves, like the tunnel in the VM, often give up both as soon
    /// as they cannot send any more, also what they have not read yet.
    fn break_peer_after(&self, last_data: Option<Instant>) {
        if let Some(last_data) = last_data {
            sleep(self.limits.reading.saturating_sub(last_data.elapsed()));
        }
        self.breaker.break_peer(self.peer);
    }

    /// Returns whether the peer got everything until the end, or until the other side broke off.
    fn copy_to_peer(
        &self,
        chunks: &mut Reader<&UnixStream>,
        last_data: &mut Option<Instant>,
    ) -> io::Result<bool> {
        let mut silence = Silence::default();
        loop {
            let error = match chunks.fill_buf() {
                Ok([]) => {
                    self.breaker.peer_has_all();
                    return Ok(self.peer.shutdown(Shutdown::Write).is_ok());
                }
                Ok(data) => {
                    if self.write_to_peer(data).is_err() {
                        return Ok(false);
                    }
                    *last_data = Some(Instant::now());
                    let length = data.len();
                    chunks.consume(length);
                    silence = Silence::default();
                    continue;
                }
                Err(error) => error,
            };
            if chunks.is_broken() {
                return Ok(true);
            }
            if !is_temporary(&error) {
                return Err(error);
            }
            silence.check(error, &self.has_sent_all)?;
        }
    }

    fn write_to_peer(&self, mut data: &[u8]) -> io::Result<()> {
        let mut peer = self.peer;
        while !data.is_empty() {
            match peer.write(data) {
                Ok(length) => data = data.get(length..).unwrap_or_default(),
                Err(error) if is_temporary(&error) && !self.breaker.is_broken() => {}
                Err(error) => return Err(error),
            }
        }
        Ok(())
    }
}

/// Counts the ticks in which nothing arrived.
#[derive(Default)]
struct Silence(u32);

impl Silence {
    /// Fails if there were too many after the other direction has ended.
    fn check(&mut self, error: io::Error, other_has_ended: &AtomicBool) -> io::Result<()> {
        if error.kind() != ErrorKind::Interrupted && other_has_ended.load(Ordering::Relaxed) {
            self.0 += 1;
            if self.0 >= MAX_SILENT_TICKS {
                return Err(error);
            }
        }
        Ok(())
    }
}

/// Reads what nobody wants, until the other side has finished. Usually, it notices soon that it can stop.
/// But if it is stuck with what it got from us, it cannot. Then this fails, after there was no `progress`
/// for some time.
fn discard(
    tunnel: &UnixStream,
    chunks: &mut Reader<&UnixStream>,
    grace: Duration,
    progress: impl Fn() -> usize,
) -> io::Result<()> {
    let _ = tunnel.set_read_timeout(Some(grace / 10));
    let mut last = progress();
    let mut since = Instant::now();
    while since.elapsed() < grace {
        let result = chunks.fill_buf().map(<[u8]>::len);
        match result {
            Ok(0) => return Ok(()),
            Ok(length) => chunks.consume(length),
            Err(_) if chunks.is_broken() => return Ok(()),
            Err(error) if is_temporary(&error) => {}
            Err(error) => return Err(error),
        }
        let now = progress();
        if now != last {
            last = now;
            since = Instant::now();
        }
    }
    Err(ErrorKind::TimedOut.into())
}

/// Nothing has happened in time, for which Unix has two names, or there was a signal.
fn is_temporary(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        ErrorKind::WouldBlock | ErrorKind::TimedOut | ErrorKind::Interrupted
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        net::TcpListener,
        thread::{self, JoinHandle},
    };

    fn tcp_pair() -> (TcpStream, TcpStream) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let stream = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        (stream, listener.accept().unwrap().0)
    }

    fn start(peer: TcpStream, tunnel: UnixStream, limits: Limits) -> JoinHandle<io::Result<()>> {
        thread::spawn(move || {
            let breaker = Breaker::default();
            pass_on_with(&peer, &tunnel, Reader::new(&tunnel), &breaker, limits)
        })
    }

    const SHORT: Limits = Limits {
        tick: Duration::from_secs(10),
        grace: Duration::from_secs(1),
        reading: Duration::from_millis(200),
        stack: STACK,
    };

    /// A program and a server with a tunnel in between.
    struct Tunnel {
        program: TcpStream,
        server: TcpStream,
        threads: [JoinHandle<io::Result<()>>; 2],
    }

    impl Tunnel {
        fn new() -> Self {
            let (program, inside) = tcp_pair();
            let (outside, server) = tcp_pair();
            let (vm, host) = UnixStream::pair().unwrap();
            let threads = [start(inside, vm, SHORT), start(outside, host, SHORT)];
            for stream in [&program, &server] {
                stream
                    .set_read_timeout(Some(Duration::from_secs(30)))
                    .unwrap();
                stream
                    .set_write_timeout(Some(Duration::from_secs(30)))
                    .unwrap();
            }
            Self {
                program,
                server,
                threads,
            }
        }

        /// Whether it has ended normally on both sides.
        fn has_worked(self) -> [bool; 2] {
            self.threads.map(|thread| thread.join().unwrap().is_ok())
        }
    }

    fn read_all(mut stream: &TcpStream) -> io::Result<Vec<u8>> {
        let mut data = Vec::new();
        stream.read_to_end(&mut data).map(|_| data)
    }

    /// Everything before the reset
    fn read_until_reset(mut stream: &TcpStream) -> Vec<u8> {
        let mut data = Vec::new();
        let error = stream.read_to_end(&mut data).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::ConnectionReset);
        data
    }

    fn reset(stream: TcpStream) {
        socket2::Socket::from(stream)
            .set_linger(Some(Duration::ZERO))
            .unwrap();
    }

    fn data(length: usize) -> Vec<u8> {
        (0..=250).cycle().take(length).collect()
    }

    #[test]
    fn both_directions_can_be_busy_and_end_on_their_own() {
        let tunnel = Tunnel::new();
        // More than fits into any buffer, before anybody reads
        let data = data(20_000_000);
        thread::scope(|scope| {
            scope.spawn(|| {
                (&tunnel.server).write_all(&data).unwrap();
                assert!(read_all(&tunnel.server).unwrap().iter().eq(&data));
                // The program still gets something after it has finished.
                (&tunnel.server).write_all(b"answer").unwrap();
                tunnel.server.shutdown(Shutdown::Write).unwrap();
            });
            let mut received = vec![0; data.len()];
            (&tunnel.program).read_exact(&mut received).unwrap();
            assert!(received.iter().eq(&data));
            (&tunnel.program).write_all(&data).unwrap();
            tunnel.program.shutdown(Shutdown::Write).unwrap();
            assert_eq!(read_all(&tunnel.program).unwrap(), b"answer");
        });
        assert_eq!(tunnel.has_worked(), [true, true]);
    }

    #[test]
    fn nobody_closes_the_tunnel_before_everything_has_arrived() {
        // What is still on the way would be lost on macOS.
        let (program, inside) = tcp_pair();
        let (vm, host) = UnixStream::pair().unwrap();
        let thread = start(inside, vm, SHORT);
        let mut chunks = Reader::new(&host);
        Writer::new(&host).end().unwrap();
        (&program).write_all(b"last").unwrap();
        drop(program);
        let mut data = Vec::new();
        chunks.read_to_end(&mut data).unwrap();
        assert_eq!(data, b"last");
        sleep(Duration::from_millis(100));
        assert!(!thread.is_finished());
        host.shutdown(Shutdown::Write).unwrap();
        chunks.wait_until_closed().unwrap();
        thread.join().unwrap().unwrap();
    }

    #[test]
    fn a_reset_is_passed_on_after_the_data() {
        for has_ended in [false, true] {
            let tunnel = Tunnel::new();
            (&tunnel.server).write_all(b"some").unwrap();
            if has_ended {
                tunnel.program.shutdown(Shutdown::Write).unwrap();
                assert_eq!(read_all(&tunnel.server).unwrap(), b"");
            }
            // Until the data is in the tunnel
            sleep(Duration::from_millis(100));
            reset(tunnel.server);
            assert_eq!(read_until_reset(&tunnel.program), b"some");
        }
    }

    #[test]
    fn there_is_time_to_read_before_a_reset() {
        for has_ended in [false, true] {
            let (program, inside) = tcp_pair();
            let (vm, host) = UnixStream::pair().unwrap();
            let _thread = start(inside, vm, SHORT);
            let mut chunks = Writer::new(&host);
            chunks.write_all(b"last").unwrap();
            if has_ended {
                chunks.end().unwrap();
            }
            chunks.break_off().unwrap();
            host.shutdown(Shutdown::Write).unwrap();
            (&program).read_exact(&mut [0; 4]).unwrap();
            let begin = Instant::now();
            // This is what makes some programs give up.
            while (&program).write_all(b"more").is_ok() {
                sleep(Duration::from_millis(1));
            }
            assert!(begin.elapsed() > SHORT.reading / 2);
        }
    }

    #[test]
    fn a_tunnel_that_is_cut_off_is_no_end() {
        for has_ended in [false, true] {
            let (program, inside) = tcp_pair();
            let (vm, host) = UnixStream::pair().unwrap();
            let thread = start(inside, vm, SHORT);
            let mut chunks = Writer::new(&host);
            chunks.write_all(b"some").unwrap();
            if has_ended {
                chunks.end().unwrap();
                let mut data = [0; 4];
                (&program).read_exact(&mut data).unwrap();
            }
            drop(host);
            assert!(thread.join().unwrap().is_err());
            if has_ended {
                // It has everything, but can still send. This is what fails.
                while (&program).write_all(b"more").is_ok() {
                    sleep(Duration::from_millis(1));
                }
            } else {
                assert_eq!(read_until_reset(&program), b"some");
            }
        }
    }

    /// A server that does not read everything answers with this, and closes the connection.
    fn answer_early(mut server: TcpStream) {
        server.read_exact(&mut [0; 1000]).unwrap();
        server.write_all(&vec![7; 50_000]).unwrap();
    }

    #[test]
    fn a_program_that_still_sends_gets_an_early_answer() {
        let Tunnel {
            program, server, ..
        } = Tunnel::new();
        thread::spawn(|| answer_early(server));
        // Without reading
        while (&program).write_all(&vec![1; 100_000]).is_ok() {}
        // The reset can come before the end.
        let mut answer = vec![0; 50_000];
        (&program).read_exact(&mut answer).unwrap();
        assert!(answer.iter().all(|byte| *byte == 7));
    }

    #[test]
    fn a_program_that_reads_nothing_learns_that_the_server_is_gone() {
        let Tunnel {
            program,
            mut server,
            ..
        } = Tunnel::new();
        thread::spawn(move || {
            server
                .set_write_timeout(Some(Duration::from_millis(100)))
                .unwrap();
            // Long enough to fill every buffer
            let begin = Instant::now();
            while begin.elapsed() < Duration::from_millis(500) {
                let _ = server.write(&vec![7; 100_000]);
            }
        });
        let error = loop {
            if let Err(error) = (&program).write_all(&vec![1; 100_000]) {
                break error;
            }
        };
        // Not after the limit of this test
        assert!(!is_temporary(&error), "{error}");
    }

    #[test]
    fn a_program_that_is_gone_ends_the_download() {
        for is_gone_before in [false, true] {
            let Tunnel {
                program, server, ..
            } = Tunnel::new();
            let begin = Instant::now();
            let send = move || while (&server).write_all(&vec![7; 100_000]).is_ok() {};
            if is_gone_before {
                // The server gets a normal end first.
                drop(program);
                sleep(Duration::from_millis(50));
                send();
            } else {
                let thread = thread::spawn(send);
                sleep(Duration::from_millis(100));
                drop(program);
                thread.join().unwrap();
            }
            // Without waiting for any limit
            assert!(begin.elapsed() < SHORT.grace);
        }
    }

    #[test]
    fn silence_only_ends_a_connection_after_one_side_has_finished() {
        let limits = Limits {
            tick: Duration::from_millis(10),
            ..SHORT
        };
        let silence = limits.tick * MAX_SILENT_TICKS;
        let (program, inside) = tcp_pair();
        let (vm, host) = UnixStream::pair().unwrap();
        let thread = start(inside, vm, limits);
        sleep(silence * 2);
        let mut chunks = Writer::new(&host);
        chunks.write_all(b"still there").unwrap();
        chunks.end().unwrap();
        assert_eq!(read_all(&program).unwrap(), b"still there");
        let begin = Instant::now();
        assert!(thread.join().unwrap().is_err());
        assert!(begin.elapsed() > silence / 2);
        let mut buffer = Vec::new();
        let error = Reader::new(&host).read_to_end(&mut buffer).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::UnexpectedEof);
    }

    #[test]
    fn a_program_that_pauses_still_gets_everything_after_the_limit() {
        let (program, inside) = tcp_pair();
        let (vm, host) = UnixStream::pair().unwrap();
        let thread = start(inside, vm, SHORT);
        // Only as much as fits into the buffers of the program's connection
        let data = data(100_000);
        let mut chunks = Writer::new(&host);
        chunks.write_all(&data).unwrap();
        chunks.end().unwrap();
        sleep(Duration::from_millis(200));
        // This is what the other side does after the limit.
        drop(host);
        assert!(thread.join().unwrap().is_err());
        assert!(read_all(&program).unwrap().iter().eq(&data));
    }

    #[test]
    fn a_connection_without_a_second_thread_is_reset() {
        let (program, inside) = tcp_pair();
        let (vm, _host) = UnixStream::pair().unwrap();
        let limits = Limits {
            // More than there are addresses
            stack: 1 << 47,
            ..SHORT
        };
        assert!(start(inside, vm, limits).join().unwrap().is_err());
        assert_eq!(read_until_reset(&program), b"");
    }

    fn start_until(
        peer: TcpStream,
        tunnel: UnixStream,
        breaker: &Breaker,
    ) -> JoinHandle<io::Result<()>> {
        let breaker = breaker.clone();
        thread::spawn(move || pass_on_until(&peer, &tunnel, Reader::new(&tunnel), &breaker))
    }

    #[test]
    fn another_thread_can_end_it_and_nobody_takes_it_for_complete() {
        for is_stuck in [false, true] {
            let (program, inside) = tcp_pair();
            let (vm, host) = UnixStream::pair().unwrap();
            let breaker = Breaker::default();
            let thread = start_until(inside, vm, &breaker);
            (&program).write_all(b"half").unwrap();
            let mut chunks = Reader::new(&host);
            let mut half = [0; 4];
            chunks.read_exact(&mut half).unwrap();
            assert_eq!(&half, b"half");
            Writer::new(&host).write_all(b"half").unwrap();
            let mut half = [0; 4];
            (&program).read_exact(&mut half).unwrap();
            assert_eq!(&half, b"half");
            if is_stuck {
                // Until every buffer is full, because the program reads nothing
                host.set_write_timeout(Some(Duration::from_millis(200)))
                    .unwrap();
                while Writer::new(&host).write_all(&[7; 1000]).is_ok() {}
            }
            let begin = Instant::now();
            breaker.break_off();
            assert!(thread.join().unwrap().is_err());
            assert!(begin.elapsed() < Duration::from_secs(5));
            // There may still be time to say that the connection is broken.
            let error = chunks.read(&mut half).unwrap_err();
            assert!(
                matches!(
                    error.kind(),
                    ErrorKind::UnexpectedEof | ErrorKind::ConnectionReset
                ),
                "{error}"
            );
            // Although the breaker still exists
            read_until_reset(&program);
        }
    }

    #[test]
    fn it_can_be_ended_before_it_starts_or_after_its_end() {
        let (program, inside) = tcp_pair();
        let (vm, _host) = UnixStream::pair().unwrap();
        let breaker = Breaker::default();
        breaker.break_off();
        assert!(start_until(inside, vm, &breaker).join().unwrap().is_err());
        assert_eq!(read_until_reset(&program), b"");

        let (program, inside) = tcp_pair();
        let (vm, host) = UnixStream::pair().unwrap();
        let breaker = Breaker::default();
        let thread = start_until(inside, vm, &breaker);
        let mut chunks = Writer::new(&host);
        chunks.write_all(b"all").unwrap();
        chunks.end().unwrap();
        program.shutdown(Shutdown::Write).unwrap();
        assert_eq!(Reader::new(&host).read(&mut [0]).unwrap(), 0);
        host.shutdown(Shutdown::Write).unwrap();
        thread.join().unwrap().unwrap();
        breaker.break_off();
        assert_eq!(read_all(&program).unwrap(), b"all");
    }

    #[test]
    fn a_connection_can_go_on_in_a_used_tunnel() {
        let (program, inside) = tcp_pair();
        let (vm, host) = UnixStream::pair().unwrap();
        let mut writer = Writer::new(&host);
        writer.write_all(b"port").unwrap();
        writer.write_all(b"early").unwrap();
        writer.end().unwrap();
        let thread = thread::spawn(move || {
            let mut chunks = Reader::new(&vm);
            chunks.read_exact(&mut [0; 4]).unwrap();
            pass_on(&inside, &vm, chunks)
        });
        assert_eq!(read_all(&program).unwrap(), b"early");
        drop(program);
        let mut chunks = Reader::new(&host);
        assert_eq!(chunks.read(&mut [0]).unwrap(), 0);
        host.shutdown(Shutdown::Write).unwrap();
        thread.join().unwrap().unwrap();
    }

    #[test]
    fn a_reason_arrives_although_the_other_side_still_sends() {
        let (program, inside) = tcp_pair();
        let (vm, host) = UnixStream::pair().unwrap();
        let thread = start(inside, vm, SHORT);
        let refusal = thread::spawn(move || {
            Writer::new(&host).write_all(b"no").unwrap();
            refuse(&host, Reader::new(&host))
        });
        (&program).write_all(&data(1_000_000)).unwrap();
        program.shutdown(Shutdown::Write).unwrap();
        assert_eq!(read_all(&program).unwrap(), b"no");
        thread.join().unwrap().unwrap();
        refusal.join().unwrap().unwrap();
    }
}

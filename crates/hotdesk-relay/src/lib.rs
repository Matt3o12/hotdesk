//! Passes on connections to a server in the VM, and always reads what the VM sends.
//!
//! On macOS, no connection to the VM gets through while the host does not read one that it has opened. That happens
//! whenever a program is suspended, or writes to a terminal that takes nothing. So a program that can get into this
//! state must not have such a connection itself.

use std::{
    io::{self, ErrorKind, Read, Write},
    net::Shutdown,
    os::unix::net::{UnixListener, UnixStream},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, MutexGuard, PoisonError, Weak,
        atomic::{AtomicUsize, Ordering},
        mpsc::channel,
    },
    thread::{Builder, scope, sleep},
    time::Duration,
};

use anyhow::{Context, Result};
use hotdesk_vm::greet;
use hotdesk_wake::Wakeable;

/// How much can wait for a client. ssh only allows the other side to send 2 MB before it has used them, but if each byte
/// comes in a packet of its own, that is almost 50 times as much. Only a VM that does not follow the rules sends more, and
/// loses its connection.
const MAX_WAITING: usize = 128 << 20;

const STACK: usize = 256 << 10;

/// How much is read or written at once
const BLOCK: usize = 64 << 10;

/// Open files that one client needs
pub const FILES_PER_CLIENT: usize = 2;

/// Counts the clients.
#[derive(Debug, Clone, Default)]
pub struct Clients(Arc<()>);

impl Clients {
    pub fn number(&self) -> usize {
        Arc::weak_count(&self.0)
    }

    fn add(&self) -> Weak<()> {
        Arc::downgrade(&self.0)
    }
}

/// Accepts clients on a new socket, in threads of its own, until this process ends. Each gets a connection to `server`,
/// which may want a `greeting` first. If there are already `max` clients, the connection of another one is closed.
pub fn listen(
    socket: &Path,
    server: PathBuf,
    greeting: Option<String>,
    max: usize,
) -> Result<Clients> {
    let listener = UnixListener::bind(socket)
        .with_context(|| format!("cannot create the socket {}", socket.display()))?;
    let clients = Clients::default();
    let counted = clients.clone();
    let accept = move || {
        loop {
            let Ok((client, _)) = listener.accept() else {
                // Probably, there are too many open files.
                sleep(Duration::from_millis(100));
                continue;
            };
            if counted.number() >= max {
                continue;
            }
            let place = counted.add();
            let (server, greeting) = (server.clone(), greeting.clone());
            // If something fails, the client only learns that the connection is closed.
            let _ = Builder::new().stack_size(STACK).spawn(move || {
                let _ = connect(&server, greeting.as_deref())
                    .and_then(|vm| Ok(pass_on(&client, &vm, MAX_WAITING)?));
                drop(place);
            });
        }
    };
    Builder::new()
        .name("relay".to_owned())
        .stack_size(STACK)
        .spawn(accept)
        .context("cannot start a thread for connections to the VM")?;
    Ok(clients)
}

fn connect(server: &Path, greeting: Option<&str>) -> Result<UnixStream> {
    let mut vm = UnixStream::connect(server)?;
    if let Some(greeting) = greeting {
        greet(&mut vm, greeting.as_bytes())?;
    }
    Ok(vm)
}

/// What the VM has sent and nobody has started to write yet. It is in one piece, because the VM decides how much arrives at
/// once: if each byte was a block of its own, it would need more than 40 times its size.
#[derive(Default)]
struct Rest(Mutex<Vec<u8>>);

impl Rest {
    /// Returns whether it was empty before.
    fn add(&self, data: &[u8]) -> bool {
        let mut rest = self.lock();
        let was_empty = rest.is_empty();
        rest.extend_from_slice(data);
        was_empty
    }

    fn take(&self) -> Vec<u8> {
        std::mem::take(&mut *self.lock())
    }

    fn lock(&self) -> MutexGuard<'_, Vec<u8>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Returns when both connections are closed. Each direction goes on by itself, however slow the other one is.
fn pass_on(client: &UnixStream, vm: &UnixStream, max: usize) -> io::Result<()> {
    let waiting = AtomicUsize::new(0);
    let rest = Rest::default();
    // Says that there is a rest again, and ends after the last one.
    let (sender, filled) = channel::<()>();
    // Ends whatever still waits for one of them.
    let close = || {
        let _ = client.shutdown(Shutdown::Both);
        let _ = vm.shutdown(Shutdown::Both);
    };
    scope(|scope| {
        let builder = || Builder::new().stack_size(STACK);
        let to_vm = builder().spawn_scoped(scope, || {
            let _ = io::copy(&mut Wakeable(client), &mut &*vm);
            // An SSH client that sends nothing more is gone.
            let _ = vm.shutdown(Shutdown::Both);
        });
        let to_client = builder().spawn_scoped(scope, || {
            'all: for () in filled {
                for block in rest.take().chunks(BLOCK) {
                    if (&*client).write_all(block).is_err() {
                        break 'all;
                    }
                    waiting.fetch_sub(block.len(), Ordering::Relaxed);
                }
            }
            close();
        });
        if let Err(error) = to_vm.and(to_client) {
            close();
            return Err(error);
        }
        let mut buffer = vec![0; BLOCK];
        loop {
            let length = match Wakeable(vm).read(&mut buffer) {
                Err(error) if error.kind() == ErrorKind::Interrupted => continue,
                Ok(0) | Err(_) => break,
                Ok(length) => length,
            };
            if waiting.fetch_add(length, Ordering::Relaxed) + length > max {
                close();
                break;
            }
            let was_empty = rest.add(buffer.get(..length).unwrap_or_default());
            if was_empty && sender.send(()).is_err() {
                break;
            }
        }
        // What still waits arrives before the client learns that this is the end.
        drop(sender);
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{thread::spawn, time::Instant};

    /// Returns a client and the server that it is connected to.
    fn connected(max: usize) -> (UnixStream, UnixStream) {
        let (client, relayed) = UnixStream::pair().unwrap();
        let (vm, server) = UnixStream::pair().unwrap();
        for end in [&client, &server] {
            end.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
            end.set_write_timeout(Some(Duration::from_secs(10)))
                .unwrap();
        }
        spawn(move || pass_on(&relayed, &vm, max));
        (client, server)
    }

    #[test]
    fn the_server_never_waits_for_the_client() {
        let (mut client, mut server) = connected(MAX_WAITING);
        let data: Vec<u8> = (0..10_000_000_u32).map(|n| n.to_le_bytes()[1]).collect();
        // Nobody reads this yet. The other direction still works.
        server.write_all(&data).unwrap();
        client.write_all(b"hi").unwrap();
        server.read_exact(&mut [0; 2]).unwrap();
        // The end does not overtake it.
        drop(server);
        let mut received = Vec::new();
        client.read_to_end(&mut received).unwrap();
        assert_eq!(received.len(), data.len());
        assert_eq!(received, data);
    }

    #[test]
    fn single_bytes_need_no_more_memory_than_others() {
        let rest = Rest::default();
        for n in 0..100_000_u32 {
            assert_eq!(rest.add(&[1]), n == 0);
        }
        let all = rest.take();
        assert_eq!(all, vec![1; 100_000]);
        assert!(all.capacity() < 3 * all.len(), "{}", all.capacity());
        assert!(rest.add(&[1]));
    }

    #[test]
    fn a_server_that_sends_too_much_is_disconnected() {
        let (mut client, mut server) = connected(1000);
        let data = vec![0; 100_000];
        // On macOS, this only fails once the relay has closed the connection, which is a moment after it has given up.
        let start = Instant::now();
        while server.write_all(&data).is_ok() {
            assert!(start.elapsed() < Duration::from_secs(10));
            sleep(Duration::from_millis(1));
        }
        assert!(client.read_to_end(&mut Vec::new()).unwrap() < 10_000_000);
    }

    #[test]
    fn the_end_of_the_client_reaches_the_server() {
        let folder = tempfile::tempdir().unwrap();
        let (socket, server) = (folder.path().join("a"), folder.path().join("b"));
        let listener = UnixListener::bind(&server).unwrap();
        let clients = listen(&socket, server, None, 1).unwrap();
        let client = UnixStream::connect(&socket).unwrap();
        let (mut server, _) = listener.accept().unwrap();
        // There is only one place.
        assert_eq!(clients.number(), 1);
        let mut second = UnixStream::connect(&socket).unwrap();
        assert_eq!(second.read(&mut [0]).unwrap(), 0);
        drop(client);
        assert_eq!(server.read(&mut [0]).unwrap(), 0);
        while clients.number() > 0 {
            sleep(Duration::from_millis(1));
        }
        // Without a server, the client learns it at once.
        drop((listener, server));
        let mut client = UnixStream::connect(&socket).unwrap();
        assert_eq!(client.read(&mut [0]).unwrap(), 0);
    }
}

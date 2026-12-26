//! The way of a connection into the VM. The program there is `hotdesk-bridge`, which describes how both sides find each
//! other.

use std::{
    collections::HashMap,
    fs::File,
    io::{self, ErrorKind, Read, Write},
    os::unix::net::{UnixListener, UnixStream},
    path::Path,
    sync::{
        Arc, Mutex, MutexGuard, PoisonError,
        mpsc::{Sender, channel},
    },
    thread::{Builder, sleep},
    time::Duration,
};

use anyhow::{Context, Result};

use crate::{
    FILES, FILES_PER_WAITING, MAX_CONNECTIONS, MAX_WAITING, MIN_WAITING, PAUSE, STACK,
    UNKNOWN_PER_CONNECTION,
};

/// How long the VM may take to say whether a program listens there. It has a shorter limit for the program.
const PATIENCE: Duration = Duration::from_secs(15);

/// How long a new tunnel may take to show its secret.
const SECRET_PATIENCE: Duration = Duration::from_secs(5);

/// Only the program in the VM that was asked for a tunnel knows it.
type Secret = [u8; 16];

/// Accepts tunnels from the VM, but only those that the host has asked for.
#[derive(Clone)]
pub struct Tunnels {
    expected: Arc<Mutex<HashMap<Secret, Sender<UnixStream>>>>,
    /// How many connections there can be at once
    pub(crate) max_connections: usize,
    /// How many further ones can wait
    pub(crate) max_waiting: usize,
}

/// Is forgotten when this is dropped.
struct Expected<'a>(&'a Tunnels, Secret);

impl Tunnels {
    /// Accepts connections on a new socket, in a thread of its own, until this process ends. With fewer `files` than
    /// [`FILES`](crate::FILES), there can be fewer connections at once.
    pub fn listen(socket: &Path, files: usize) -> Result<Self> {
        let listener = UnixListener::bind(socket)
            .with_context(|| format!("cannot create the socket {}", socket.display()))?;
        let share = |max: usize| (files.min(FILES) * max / FILES).max(1);
        let tunnels = Self {
            expected: Arc::default(),
            max_connections: share(MAX_CONNECTIONS),
            max_waiting: share(MAX_WAITING).max(MIN_WAITING.min(files / FILES_PER_WAITING)),
        };
        let accepted = tunnels.clone();
        Builder::new()
            .name("tunnels".to_owned())
            .stack_size(STACK)
            .spawn(move || accepted.accept(&listener))
            .context("cannot start a thread for ports")?;
        Ok(tunnels)
    }

    /// Only starts threads, because macOS refuses further connections as soon as 128 wait.
    fn accept(&self, listener: &UnixListener) {
        // How many have not shown a secret yet. The VM is not trusted, so there has to be a limit. Further ones are closed,
        // so this is more than the host ever asks for at once.
        let unknown = Arc::new(());
        let max_unknown = UNKNOWN_PER_CONNECTION * (self.max_connections + self.max_waiting);
        loop {
            let Ok((tunnel, _)) = listener.accept() else {
                // Probably, there are too many open files.
                sleep(PAUSE);
                continue;
            };
            if Arc::weak_count(&unknown) >= max_unknown {
                continue;
            }
            let place = Arc::downgrade(&unknown);
            let tunnels = self.clone();
            // If there cannot be another thread, this closes the tunnel.
            let _ = Builder::new().stack_size(STACK).spawn(move || {
                // Closes it if nobody waits for it, or not any more.
                let _ = tunnels.assign(tunnel);
                drop(place);
            });
        }
    }

    fn assign(&self, mut tunnel: UnixStream) -> io::Result<()> {
        // macOS copies this from the listener.
        tunnel.set_nonblocking(false)?;
        tunnel.set_read_timeout(Some(SECRET_PATIENCE))?;
        let mut secret = Secret::default();
        tunnel.read_exact(&mut secret)?;
        let expected = self.lock().remove(&secret);
        if let Some(expected) = expected {
            let _ = expected.send(tunnel);
        }
        Ok(())
    }

    fn lock(&self) -> MutexGuard<'_, HashMap<Secret, Sender<UnixStream>>> {
        self.expected.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Returns a tunnel to this port of the VM. `vm` is a new connection to the program there.
    pub fn open(&self, mut vm: UnixStream, port: u16) -> io::Result<UnixStream> {
        let mut secret = Secret::default();
        File::open("/dev/urandom")?.read_exact(&mut secret)?;
        let (sender, tunnel) = channel();
        self.lock().insert(secret, sender);
        let _expected = Expected(self, secret);
        vm.set_read_timeout(Some(PATIENCE))?;
        vm.write_all(&port.to_be_bytes())?;
        vm.write_all(&secret)?;
        let mut answer = [0];
        vm.read_exact(&mut answer)?;
        if answer != [1] {
            return Err(ErrorKind::ConnectionRefused.into());
        }
        // The VM waits for this. It has opened the tunnel before it answered.
        drop(vm);
        tunnel
            .recv_timeout(SECRET_PATIENCE)
            .map_err(io::Error::other)
    }
}

impl Drop for Expected<'_> {
    fn drop(&mut self) {
        self.0.lock().remove(&self.1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn some_can_wait_even_with_few_files() {
        let folder = tempfile::tempdir().unwrap();
        for (files, waiting) in [
            (0, 1),
            (30, 6),
            (190, 38),
            (600, 50),
            (FILES, MAX_WAITING),
            (usize::MAX, MAX_WAITING),
        ] {
            let tunnels = Tunnels::listen(&folder.path().join(files.to_string()), files).unwrap();
            assert_eq!(tunnels.max_waiting, waiting, "{files}");
        }
    }

    #[test]
    fn only_expected_tunnels_are_accepted() {
        let folder = tempfile::tempdir().unwrap();
        let socket = folder.path().join("s");
        let tunnels = Tunnels::listen(&socket, FILES).unwrap();
        // Nobody waits for this one.
        let mut other = UnixStream::connect(&socket).unwrap();
        other.write_all(&Secret::default()).unwrap();
        assert_eq!(other.read(&mut [0]).unwrap(), 0);

        let (vm, mut bridge) = UnixStream::pair().unwrap();
        let opened = Builder::new()
            .spawn({
                let tunnels = tunnels.clone();
                move || tunnels.open(vm, 3000)
            })
            .unwrap();
        let mut question = [0; 18];
        bridge.read_exact(&mut question).unwrap();
        assert_eq!(question[..2], 3000_u16.to_be_bytes());
        let mut tunnel = UnixStream::connect(&socket).unwrap();
        tunnel.write_all(&question[2..]).unwrap();
        tunnel.write_all(b"hi").unwrap();
        bridge.write_all(&[1]).unwrap();
        let mut found = [0; 2];
        let mut opened = opened.join().unwrap().unwrap();
        opened.read_exact(&mut found).unwrap();
        assert_eq!(&found, b"hi");
        // A secret is only good for one tunnel.
        let mut again = UnixStream::connect(&socket).unwrap();
        again.write_all(&question[2..]).unwrap();
        assert_eq!(again.read(&mut [0]).unwrap(), 0);

        let (vm, bridge) = UnixStream::pair().unwrap();
        drop(bridge);
        assert!(tunnels.open(vm, 3000).is_err());
        assert!(tunnels.lock().is_empty());
    }
}

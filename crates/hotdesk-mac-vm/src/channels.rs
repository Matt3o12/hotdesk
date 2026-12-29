//! Connects ports of the VM with Unix sockets of the host.

use std::{
    os::unix::net::{UnixListener, UnixStream},
    path::Path,
    sync::mpsc::channel,
    thread::{Builder, sleep},
    time::Duration,
};

use anyhow::{Context, Result};
use hotdesk_virtualization::{Handler, Vm};
use hotdesk_vm::{Channel, Direction};
use rustix::io::Errno;

use crate::connection::{STACK, pass_on};

/// A socket for connections to the VM
pub struct Listener {
    port: u32,
    socket: UnixListener,
}

/// The ports that the VM can connect to, and what happens then
type Doors = Vec<(u32, Handler)>;

/// Creates the sockets, so that somebody can connect as soon as the VM runs.
pub fn prepare(channels: &[Channel]) -> Result<(Doors, Vec<Listener>)> {
    let mut doors = Vec::new();
    let mut listeners = Vec::new();
    for channel in channels {
        let port = channel.port;
        match channel.direction {
            Direction::ToVm => listeners.push(Listener::new(port, &channel.socket)?),
            Direction::ToHost => {
                let socket = channel.socket.clone();
                let door: Handler = Box::new(move |vm| {
                    let socket = socket.clone();
                    in_background(move || {
                        if let Ok(host) = UnixStream::connect(socket) {
                            pass_on(&host, &vm);
                        }
                    });
                });
                doors.push((port, door));
            }
        }
    }
    Ok((doors, listeners))
}

impl Listener {
    fn new(port: u32, path: &Path) -> Result<Self> {
        let socket = UnixListener::bind(path)
            .with_context(|| format!("cannot create the socket {}", path.display()))?;
        Ok(Self { port, socket })
    }

    pub fn start(self, vm: Vm) -> Result<()> {
        let port = self.port;
        let (sender, accepted) = channel::<UnixStream>();
        // macOS refuses further connections as soon as 128 wait, and starting a thread takes longer than to accept one.
        let accept = move || {
            loop {
                match self.socket.accept() {
                    Ok((host, _)) => {
                        let _ = sender.send(host);
                    }
                    // There are too many open files, or there is too little memory.
                    Err(error)
                        if let Some(Errno::MFILE | Errno::NFILE | Errno::NOBUFS | Errno::NOMEM) =
                            Errno::from_io_error(&error) =>
                    {
                        sleep(Duration::from_millis(100));
                    }
                    // Somebody has given up. The others must not wait for that.
                    Err(_) => {}
                }
            }
        };
        let serve = move || {
            for host in accepted {
                in_background(move || {
                    if let Ok(vm) = vm.connect(port) {
                        pass_on(&host, &vm);
                    }
                });
            }
        };
        Builder::new().stack_size(STACK).spawn(serve)?;
        Builder::new().stack_size(STACK).spawn(accept)?;
        Ok(())
    }
}

/// If something fails, and also if there are too many threads, the other side only learns that the connection is closed.
fn in_background(work: impl FnOnce() + Send + 'static) {
    let _ = Builder::new().stack_size(STACK).spawn(work);
}

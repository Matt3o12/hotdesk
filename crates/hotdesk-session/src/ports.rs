//! The ports of a running session, and the commands that reach it.

use std::{
    io,
    os::unix::net::UnixStream,
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

use anyhow::{Context, Result};
use hotdesk_control::{Answer, Answered, Failure, Request, ask, serve};
use hotdesk_notice::notice;
use hotdesk_ports::{Port, Ports, Tunnels};
use hotdesk_running::Session;
use hotdesk_vm::greet;

/// Next to the sockets that lead to the VM. Not longer than them, because the path must be short.
const SOCKET: &str = "ctl.sock";

/// How long the hypervisor may take to connect.
const PATIENCE: Duration = Duration::from_secs(5);

/// The way to `hotdesk-bridge` in the VM
pub struct Way {
    pub socket: PathBuf,
    /// Some backends need this before the connection leads to the VM.
    pub greeting: Option<String>,
}

impl Way {
    fn connect(&self) -> io::Result<UnixStream> {
        let mut tunnel = UnixStream::connect(&self.socket)?;
        if let Some(greeting) = &self.greeting {
            tunnel.set_read_timeout(Some(PATIENCE))?;
            greet(&mut tunnel, greeting.as_bytes()).map_err(io::Error::other)?;
        }
        Ok(tunnel)
    }
}

/// A session that runs, and that commands can ask for something
#[derive(Debug)]
pub struct Contact {
    pub session: Session,
    pub(crate) folder: PathBuf,
}

impl Contact {
    /// Only waits for a short time.
    pub fn ask(&self, request: Request) -> Result<Answered, Failure> {
        ask(&self.folder.join(SOCKET), &self.session.id, request)
    }
}

/// The ports that are available from the start. When this is dropped, all connections end, also those of other ports.
pub struct Open {
    ports: Arc<Ports>,
    _open: Vec<Arc<Port>>,
}

impl Drop for Open {
    fn drop(&mut self) {
        self.ports.end();
    }
}

/// Makes these ports of the VM available, as long as the result is there. Commands can ask for more until this process
/// ends, if they mean the session with this ID. A port that is not possible does not prevent the session.
pub fn start(
    folder: &Path,
    id: String,
    tunnels: Tunnels,
    way: Way,
    wanted: &[u16],
) -> Result<Open> {
    let ports = Arc::new(Ports::new(tunnels, move || way.connect()));
    let mut open = Vec::new();
    for (wanted, port) in wanted.iter().zip(ports.open_all(wanted)) {
        match port {
            Ok(port) => {
                if port.host != *wanted {
                    notice(format!(
                        "port {wanted} is in use on this computer, so port {wanted} of the VM is available as \
                         localhost:{}",
                        port.host
                    ));
                }
                open.push(port);
            }
            Err(error) => notice(format!(
                "port {wanted} of the VM is not available: {error:#}"
            )),
        }
    }
    let for_commands = Arc::clone(&ports);
    serve(&folder.join(SOCKET), id, move |request| {
        answer(&for_commands, request)
    })
    .context("cannot listen to other commands")?;
    Ok(Open { ports, _open: open })
}

/// The port has to be kept until whoever asks for it is gone.
fn answer(ports: &Ports, request: &Request) -> (Answer, Option<Arc<Port>>) {
    let describe = |(vm, host)| hotdesk_control::Port { vm, host };
    match request {
        Request::Ports => {
            let list = ports.list().into_iter().map(describe);
            (Answer::Ports(list.collect()), None)
        }
        Request::Forward { vm: 0, .. } | Request::Forward { host: Some(0), .. } => {
            (Answer::Refused("there is no port 0".to_owned()), None)
        }
        Request::Forward { vm, host } => match ports.open(*vm, *host) {
            Ok(port) => {
                let answer = Answer::Forwarded(describe((port.vm, port.host)));
                (answer, Some(port))
            }
            Err(error) => (Answer::Refused(format!("{error:#}")), None),
        },
    }
}

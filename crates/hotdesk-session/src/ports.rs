//! The ports of a running session, the commands that reach it, and what its VM uses.

use std::{
    io,
    os::{fd::OwnedFd, unix::net::UnixStream},
    path::{Path, PathBuf},
    sync::Arc,
    thread,
    time::Duration,
};

use anyhow::{Context, Result};
use hotdesk_control::{Answer, Answered, Failure, Request, ask, serve};
use hotdesk_notice::notice;
use hotdesk_ports::{Port, Ports, Tunnels};
use hotdesk_running::Session;
use hotdesk_usage::Usage;
use hotdesk_vm::greet;

use crate::{
    DISK,
    door::{Door, Place},
};

/// Next to the sockets that lead to the VM. Not longer than them, because the path must be short.
pub const SOCKET: &str = "ctl.sock";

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
#[derive(Debug, Clone)]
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

/// Where a browser finds this port of a session. Browsers know without asking anybody that the name means this computer,
/// and keep the cookies of each name apart. Nobody else looks at the name.
pub fn url(name: &str, port: u16) -> String {
    format!("http://{name}.localhost:{port}")
}

/// The name of the session that uses this port of the host
pub fn owner(sessions: &[Contact], port: u16) -> Option<String> {
    let ports = ports(sessions);
    let uses = |ports: &Result<Vec<_>, _>| {
        let mut ports = ports.iter().flatten();
        ports.any(|one: &hotdesk_control::Port| one.host == port)
    };
    let found = sessions.iter().zip(&ports).find(|(_, ports)| uses(ports));
    found.map(|(contact, _)| contact.session.name.clone())
}

/// The ports of each of these sessions. One that does not answer takes a while, but only once.
pub fn ports(sessions: &[Contact]) -> Vec<Result<Vec<hotdesk_control::Port>, Failure>> {
    let ask = |contact: &Contact| match contact.ask(Request::Ports)?.answer {
        Answer::Ports(ports) => Ok(ports),
        _ => Err(Failure::OtherVersion),
    };
    thread::scope(|scope| {
        let threads: Vec<_> = sessions
            .iter()
            .map(|contact| scope.spawn(move || ask(contact)))
            .collect();
        let ports = threads.into_iter().map(thread::ScopedJoinHandle::join);
        ports
            .map(|ports| ports.unwrap_or(Err(Failure::Silent)))
            .collect()
    })
}

/// How much of the host the VM of each of these sessions uses. No session is asked, so this also works for one that does not
/// answer, and for those of older versions. Takes a moment.
pub fn usage(sessions: &[Contact]) -> Vec<Usage> {
    let vms: Vec<_> = sessions
        .iter()
        .map(|Contact { folder, .. }| hotdesk_usage::Vm {
            process: hotdesk_run::vm_id(folder),
            disk: folder.join(DISK),
        })
        .collect();
    hotdesk_usage::measure(&vms)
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
/// ends, if they mean this session. A port that is not possible does not prevent the session.
pub fn start(
    folder: &Path,
    id: String,
    name: &str,
    tunnels: Tunnels,
    way: Way,
    wanted: &[u16],
    door: Arc<Door>,
) -> Result<Open> {
    let ports = Arc::new(Ports::new(tunnels, move || way.connect()));
    let mut open = Vec::new();
    for (wanted, port) in wanted.iter().zip(ports.open_all(wanted)) {
        match port {
            Ok(port) => {
                if port.host != *wanted {
                    let reason = if *wanted < 1024 {
                        "is in use, or needs special rights"
                    } else {
                        "is not available"
                    };
                    notice(format!(
                        "port {wanted} of this computer {reason}, so port {wanted} of the VM is available as \
                         localhost:{}, and for browsers as {}. 'hotdesk list' shows the ports of all sessions",
                        port.host,
                        url(name, port.host)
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
        answer(&for_commands, &door, request)
    })
    .context("cannot listen to other commands")?;
    Ok(Open { ports, _open: open })
}

/// Belongs to whoever has asked for it.
type Kept = (Option<Arc<Port>>, Option<Place>);

/// What it returns last has to be kept until whoever asks for it is gone.
fn answer(ports: &Ports, door: &Door, request: &Request) -> (Answer, Vec<OwnedFd>, Kept) {
    let describe = |port: &Port| hotdesk_control::Port {
        vm: port.vm,
        host: port.host,
        address: port.address,
    };
    let forwarded = |port: Result<Arc<Port>>| match port {
        Ok(port) => (
            Answer::Forwarded(describe(&port)),
            Vec::new(),
            (Some(port), None),
        ),
        Err(error) => (
            Answer::Refused(format!("{error:#}")),
            Vec::new(),
            (None, None),
        ),
    };
    let answer = match request {
        Request::Enter => {
            let (answer, allowed) = door.answer();
            let (end, place) = allowed.unzip();
            return (answer, end.into_iter().collect(), (None, place));
        }
        Request::Ports => Answer::Ports(ports.list().iter().map(|p| describe(p)).collect()),
        Request::Forward { vm: 0, .. }
        | Request::Forward { host: Some(0), .. }
        | Request::ForwardToOthers { vm: 0, .. }
        | Request::ForwardToOthers { host: 0, .. } => {
            Answer::Refused("there is no port 0".to_owned())
        }
        &Request::Forward { vm, host } => return forwarded(ports.open(vm, host)),
        &Request::ForwardToOthers { vm, host, address } => {
            return forwarded(ports.open_to_others(vm, host, address));
        }
    };
    (answer, Vec::new(), (None, None))
}

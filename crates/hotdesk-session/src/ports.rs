//! The ports of a running session, and the commands that reach it.

use std::{
    io,
    net::TcpStream,
    os::{
        fd::{BorrowedFd, OwnedFd},
        unix::net::UnixStream,
    },
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

use anyhow::{Context, Result};
use hotdesk_control::{Answer, Answered, Failure, Request, ask, serve};
use hotdesk_names::url;
use hotdesk_notice::notice;
use hotdesk_ports::{Port, Ports, Refusal, Tunnels, Wanted};
use hotdesk_running::Session;
use hotdesk_vm::greet;

use crate::{
    door::{Door, Place},
    names::Sessions,
};

/// Next to the sockets that lead to the VM. Not longer than them, because the path must be short.
pub const SOCKET: &str = "ctl.sock";

/// How long the hypervisor may take to connect.
const PATIENCE: Duration = Duration::from_secs(5);

/// How long to wait until it is clear where the name of the session leads. Usually, this takes a few milliseconds.
const MAX_ASKING: Duration = Duration::from_millis(100);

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
        self.ask_with(request, &[])
    }

    /// The same with files that belong to the request
    pub(crate) fn ask_with(
        &self,
        request: Request,
        files: &[BorrowedFd],
    ) -> Result<Answered, Failure> {
        ask(&self.folder.join(SOCKET), &self.session.id, request, files)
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
/// ends, if they mean this session. A port that is not possible does not prevent the session.
pub fn start(
    folder: &Path,
    name: &str,
    others: Sessions,
    tunnels: Tunnels,
    way: Way,
    wanted: &[Wanted],
    door: Arc<Door>,
) -> Result<Open> {
    let id = others.id.clone();
    let sessions = others.clone();
    let ports = Arc::new(Ports::new(
        name.to_owned(),
        tunnels,
        move || way.connect(),
        others,
    ));
    let mut open = Vec::new();
    for (Wanted { vm: wanted, .. }, port) in wanted.iter().zip(ports.open_all(wanted)) {
        match port {
            Ok(port) => {
                if port.host != *wanted {
                    let owner = sessions.owner(*wanted, MAX_ASKING);
                    let owner = owner.map(|owner| format!(" by the session '{owner}'"));
                    let browsers = port.settled_name(MAX_ASKING).map(|named| url(name, named));
                    let browsers = browsers.map(|url| format!(", and for browsers as {url}"));
                    notice(format!(
                        "port {wanted} is in use on this computer{}, so port {wanted} of the VM is available as \
                         localhost:{}{}",
                        owner.unwrap_or_default(),
                        port.host,
                        browsers.unwrap_or_default()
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
    serve(&folder.join(SOCKET), id, move |request, files| {
        answer(&for_commands, &door, request, files)
    })
    .context("cannot listen to other commands")?;
    Ok(Open { ports, _open: open })
}

/// Belongs to whoever has asked for it.
type Kept = (Option<Arc<Port>>, Option<Place>);

/// What it returns last has to be kept until whoever asks for it is gone.
fn answer(
    ports: &Ports,
    door: &Door,
    request: &Request,
    mut files: Vec<OwnedFd>,
) -> (Answer, Vec<OwnedFd>, Kept) {
    let describe = |port: &Port| hotdesk_control::Port {
        vm: port.vm,
        host: port.host,
        named: port.named(),
        exclusive: port.exclusive,
    };
    let refuse = |reason: &str| Answer::Refused(reason.to_owned());
    let answer = match request {
        Request::Enter => {
            let (answer, allowed) = door.answer();
            let (end, place) = allowed.unzip();
            return (answer, end.into_iter().collect(), (None, place));
        }
        Request::Ports => Answer::Ports(ports.list().iter().map(|p| describe(p)).collect()),
        Request::Forward { vm: 0, .. } | Request::Forward { host: Some(0), .. } => {
            refuse("there is no port 0")
        }
        &Request::Forward {
            vm,
            host,
            exclusive,
        } => match ports.open(Wanted { vm, exclusive }, host) {
            Ok(port) => {
                // The command says it to the user.
                port.settled_name(MAX_ASKING);
                return (
                    Answer::Forwarded(describe(&port)),
                    Vec::new(),
                    (Some(port), None),
                );
            }
            Err(error) => refuse(&format!("{error:#}")),
        },
        Request::Listeners { port } => match ports.share(*port) {
            Some(shared) => match shared.send() {
                Ok((files, number)) => {
                    let owner = shared.owner_id.clone();
                    return (Answer::Listeners { number, owner }, files, (None, None));
                }
                Err(error) => refuse(&error.to_string()),
            },
            None => refuse("not here"),
        },
        Request::Connection { port } | Request::Return { port } => {
            let Some(client) = files.pop().map(TcpStream::from) else {
                return (refuse("there is no connection"), Vec::new(), (None, None));
            };
            let taken = match request {
                Request::Return { .. } => ports.take_back(*port, client),
                _ => ports.take(*port, client),
            };
            match taken {
                Ok(()) => Answer::Taken,
                Err(Refusal::Full(_)) => Answer::Full,
                Err(Refusal::Missing(reason) | Refusal::Unavailable(reason)) => refuse(&reason),
            }
        }
    };
    (answer, Vec::new(), (None, None))
}

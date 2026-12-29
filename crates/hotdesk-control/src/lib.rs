//! How commands talk to a running session, over a Unix socket.
//!
//! Sessions of different versions of hotdesk run at once. Each message is a line of JSON with the version of these
//! rules, which only changes if an older program would misunderstand something. A request that a session does not know is
//! answered as such.
//!
//! Open files can belong to an answer. Then both sides have them.
//!
//! Whoever can open the socket can ask for everything here. It belongs into a folder that only the user can open, and
//! that no VM can see.

use std::{
    ffi::OsString,
    fmt,
    io::{self, ErrorKind, IoSlice, IoSliceMut, Read, Write},
    mem::MaybeUninit,
    net::Ipv4Addr,
    os::{
        fd::{AsFd, BorrowedFd, OwnedFd},
        unix::net::{UnixListener, UnixStream},
    },
    path::Path,
    sync::Arc,
    thread::{Builder, sleep},
    time::Duration,
};

use anyhow::{Context, Result};
use rustix::{
    cmsg_space,
    io::{FdFlags, fcntl_setfd},
    net::{
        RecvAncillaryBuffer, RecvAncillaryMessage, RecvFlags, SendAncillaryBuffer,
        SendAncillaryMessage, SendFlags, recv, recvmsg, sendmsg,
    },
};
use serde::{Deserialize, Serialize, de::DeserializeOwned};

const VERSION: u32 = 1;

/// More than any question needs.
const MAX_QUESTION: usize = 64 << 10;

/// More than any answer needs. Variables can be long, and take several times their size here. More than this would also be
/// too much for a program.
const MAX_ANSWER: usize = 32 << 20;

/// How many files a message can have
const MAX_FILES: usize = 1;

/// More commands than anybody runs at the same time. Further ones are refused.
const MAX_CONNECTIONS: usize = 100;

/// How long the other side may take for a message. Nothing here has to wait for a VM.
const PATIENCE: Duration = Duration::from_secs(2);

const STACK: usize = 256 << 10;

/// Programs that hotdesk starts must not get files that arrive.
#[cfg(target_os = "linux")]
const RECEIVE: RecvFlags = RecvFlags::CMSG_CLOEXEC;

/// macOS can only do this afterwards.
#[cfg(not(target_os = "linux"))]
const RECEIVE: RecvFlags = RecvFlags::empty();

/// A port of the VM that is available on the host.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Port {
    pub vm: u16,
    pub host: u16,
    /// Everybody who can reach this address of the host can use it, too. Older versions do not have that.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub address: Option<Ipv4Addr>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Request {
    /// Which ports are available on the host?
    Ports,
    /// Make a port available until this connection ends. Without a port on the host, the session chooses one.
    Forward { vm: u16, host: Option<u16> },
    /// The same, but for everybody who can reach this address of the host. An older version would ignore the address in
    /// the other request, but refuses this one.
    ForwardToOthers {
        vm: u16,
        host: u16,
        address: Ipv4Addr,
    },
    /// Let the user run another program in the VM.
    Enter,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Answer {
    Ports(Vec<Port>),
    Forwarded(Port),
    /// The VM can run other programs. Comes with a file that ends when they have to.
    Entered {
        /// The folder of the project
        project: OsString,
        /// Can contain secrets
        variables: Vec<(String, OsString)>,
        /// Missing if the user has none or does not want it, and in older versions
        #[serde(default, skip_serializing_if = "Option::is_none")]
        editor: Option<Editor>,
    },
    /// The VM is not ready yet.
    Starting,
    /// Not possible, for this reason
    Refused(String),
    /// The question was for another session. The files of one that has ended can get a new owner.
    OtherSession,
    /// This version of hotdesk does not know the request.
    Unknown,
}

/// How files of the VM open on the host
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Editor {
    /// For a shell
    pub command: String,
    /// How long a dialog is there before keys count
    pub delay: Duration,
}

/// What a command sends
#[derive(Serialize, Deserialize)]
struct Question {
    /// The ID of the session that it means
    session: String,
    request: Request,
}

/// Every message says first which rules it follows.
#[derive(Serialize, Deserialize)]
struct Message<T> {
    version: u32,
    #[serde(flatten)]
    content: Content<T>,
}

#[derive(Serialize, Deserialize)]
struct Content<T> {
    message: T,
}

/// Why there is no answer. The messages belong after the name of the session.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Failure {
    /// Nobody listens. The session is just starting or ending, or older than this.
    Missing,
    /// Somebody listens, but does not say anything in time.
    Silent,
    /// Another session has taken its place.
    Ended,
    /// Another version of hotdesk, which does not know the request, or answers in a way that this one does not know
    OtherVersion,
}

impl fmt::Display for Failure {
    fn fmt(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
        formatter.write_str(match self {
            Self::Missing => {
                "cannot be reached. It is still starting or already ending, or it runs with an older hotdesk"
            }
            Self::Silent => "does not answer",
            Self::Ended => "has ended",
            Self::OtherVersion => {
                "runs with another version of hotdesk, which cannot do this. A new session can"
            }
        })
    }
}

impl std::error::Error for Failure {}

/// Answers requests on a new socket, in threads of its own, until this process ends. Refuses those that do not mean the
/// session with this ID. `answer` returns the files of the answer, too. What it returns besides that is dropped when the
/// other side closes the connection.
pub fn serve<T: Send + 'static>(
    socket: &Path,
    id: String,
    answer: impl Fn(&Request) -> (Answer, Vec<OwnedFd>, T) + Send + Sync + 'static,
) -> Result<()> {
    let listener = UnixListener::bind(socket)
        .with_context(|| format!("cannot create the socket {}", socket.display()))?;
    let answer = Arc::new(move |question: &Question| {
        if question.session == id {
            let (answer, files, value) = answer(&question.request);
            (answer, files, Some(value))
        } else {
            (Answer::OtherSession, Vec::new(), None)
        }
    });
    let accept = move || {
        // Every connection has a copy.
        let count = Arc::new(());
        loop {
            match listener.accept() {
                Ok((client, _)) if Arc::strong_count(&count) <= MAX_CONNECTIONS => {
                    let (answer, place) = (Arc::clone(&answer), Arc::clone(&count));
                    // Without another thread, this closes the connection.
                    let _ = Builder::new().stack_size(STACK).spawn(move || {
                        // The other side is gone then.
                        let _ = handle(client, &*answer);
                        drop(place);
                    });
                }
                Ok(_) => {}
                // Probably, there are too many open files.
                Err(_) => sleep(Duration::from_millis(100)),
            }
        }
    };
    Builder::new()
        .name("control".to_owned())
        .stack_size(STACK)
        .spawn(accept)
        .context("cannot start a thread for commands")?;
    Ok(())
}

fn handle<T>(
    client: UnixStream,
    answer: &impl Fn(&Question) -> (Answer, Vec<OwnedFd>, T),
) -> io::Result<()> {
    client.set_read_timeout(Some(PATIENCE))?;
    client.set_write_timeout(Some(PATIENCE))?;
    // Older versions can send files with a request that this one does not know.
    let (line, _) = receive(&client, MAX_QUESTION)?;
    let Some(question) = parse(&line) else {
        return send(&client, Answer::Unknown, &[]);
    };
    // Whoever has asked does not wait for ever, and has then said that it did not work. After a pause, such as when the
    // computer was asleep, nothing may happen any more.
    if is_closed(&client) {
        return Ok(());
    }
    // The value has to live until the end of this function.
    let (answer, files, _value) = answer(&question);
    let borrowed: Vec<_> = files.iter().map(AsFd::as_fd).collect();
    send(&client, answer, &borrowed)?;
    drop(files);
    client.set_read_timeout(None)?;
    wait_for_end(client);
    Ok(())
}

/// Whether the other side has closed the connection. Does not wait.
fn is_closed(stream: &UnixStream) -> bool {
    let flags = RecvFlags::PEEK | RecvFlags::DONTWAIT;
    recv(stream, &mut [0; 1], flags).is_ok_and(|(length, _)| length == 0)
}

/// Returns when the other side has closed the connection.
fn wait_for_end(mut stream: UnixStream) {
    let mut buffer = [0; 100];
    loop {
        match stream.read(&mut buffer) {
            Ok(0) => return,
            Err(error) if error.kind() != ErrorKind::Interrupted => return,
            _ => {}
        }
    }
}

/// An answer, and the connection that it came over
#[derive(Debug)]
pub struct Answered {
    pub answer: Answer,
    pub files: Vec<OwnedFd>,
    connection: UnixStream,
}

impl Answered {
    /// Returns when the session has ended.
    pub fn wait(self) {
        // The timeout is only for messages. Without this, it would look like the end.
        if self.connection.set_read_timeout(None).is_ok() {
            wait_for_end(self.connection);
        }
    }
}

/// Asks the session with this ID, which listens on this socket. Only waits for a short time.
pub fn ask(socket: &Path, id: &str, request: Request) -> Result<Answered, Failure> {
    let connection = UnixStream::connect(socket).map_err(|_| Failure::Missing)?;
    let exchange = || {
        connection.set_read_timeout(Some(PATIENCE))?;
        connection.set_write_timeout(Some(PATIENCE))?;
        let session = id.to_owned();
        send(&connection, Question { session, request }, &[])?;
        receive(&connection, MAX_ANSWER)
    };
    let (line, files) = exchange().map_err(|error| match error.kind() {
        ErrorKind::WouldBlock | ErrorKind::TimedOut => Failure::Silent,
        _ => Failure::Missing,
    })?;
    match parse(&line) {
        Some(Answer::Unknown) | None => Err(Failure::OtherVersion),
        Some(Answer::OtherSession) => Err(Failure::Ended),
        Some(answer) => Ok(Answered {
            answer,
            files,
            connection,
        }),
    }
}

fn send<T: Serialize>(mut stream: &UnixStream, message: T, files: &[BorrowedFd]) -> io::Result<()> {
    if files.len() > MAX_FILES {
        return Err(io::Error::other("too many files for a message"));
    }
    let mut line = serde_json::to_vec(&Message {
        version: VERSION,
        content: Content { message },
    })?;
    line.push(b'\n');
    let mut space = [MaybeUninit::uninit(); cmsg_space!(ScmRights(MAX_FILES))];
    let mut control = SendAncillaryBuffer::new(&mut space);
    if !files.is_empty() {
        control.push(SendAncillaryMessage::ScmRights(files));
    }
    // The files belong to the first byte that is sent.
    let sent = loop {
        let data = [IoSlice::new(&line)];
        match sendmsg(stream, &data, &mut control, SendFlags::empty()) {
            Err(error) if error.kind() == ErrorKind::Interrupted => {}
            result => break result?,
        }
    };
    stream.write_all(line.get(sent..).unwrap_or_default())
}

/// A line, and the files that came with it
fn receive(stream: &UnixStream, max: usize) -> io::Result<(Vec<u8>, Vec<OwnedFd>)> {
    let (mut line, mut files) = (Vec::new(), Vec::new());
    let mut buffer = vec![0; 4096];
    while !line.ends_with(b"\n") {
        let mut space = [MaybeUninit::uninit(); cmsg_space!(ScmRights(MAX_FILES))];
        let mut control = RecvAncillaryBuffer::new(&mut space);
        let mut data = [IoSliceMut::new(&mut buffer)];
        let received = match recvmsg(stream, &mut data, &mut control, RECEIVE) {
            Err(error) if error.kind() == ErrorKind::Interrupted => continue,
            result => result?.bytes,
        };
        for message in control.drain() {
            if let RecvAncillaryMessage::ScmRights(received) = message {
                files.extend(received);
            }
        }
        line.extend(buffer.get(..received).unwrap_or_default());
        if received == 0 || line.len() > max || files.len() > MAX_FILES {
            return Err(ErrorKind::UnexpectedEof.into());
        }
    }
    if RECEIVE.is_empty() {
        for file in &files {
            fcntl_setfd(file, FdFlags::CLOEXEC)?;
        }
    }
    Ok((line, files))
}

/// Nothing if it follows other rules.
fn parse<T: DeserializeOwned>(line: &[u8]) -> Option<T> {
    let message: Message<T> = serde_json::from_slice(line).ok()?;
    (message.version == VERSION).then_some(message.content.message)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        fs,
        os::unix::ffi::OsStringExt,
        path::PathBuf,
        sync::{
            Mutex,
            mpsc::{Receiver, Sender, channel},
        },
        thread,
        time::Instant,
    };
    use tempfile::{TempDir, tempdir};

    const PORT: Port = Port {
        vm: 3000,
        host: 3001,
        address: None,
    };

    /// What versions without addresses understand
    #[derive(Deserialize)]
    #[serde(rename_all = "kebab-case")]
    #[expect(dead_code, reason = "it only matters whether it can be read")]
    enum Old {
        Forward { vm: u16, host: Option<u16> },
    }

    const ID: &str = "5e55";

    /// As much as a program can get, with characters that are no text.
    fn long_answer() -> Answer {
        let value = OsString::from_vec(vec![0xff; 2 << 20]);
        Answer::Entered {
            project: OsString::from_vec(vec![b'/', 0xfe]),
            variables: vec![("LONG".to_owned(), value)],
            editor: None,
        }
    }

    /// Says when it is dropped.
    struct Held(Sender<()>);

    impl Drop for Held {
        fn drop(&mut self) {
            let _ = self.0.send(());
        }
    }

    fn session() -> (TempDir, PathBuf, Receiver<()>) {
        session_with(Vec::new())
    }

    /// Whoever enters gets these files.
    fn session_with(files: Vec<OwnedFd>) -> (TempDir, PathBuf, Receiver<()>) {
        let files = Mutex::new(files);
        let folder = tempdir().unwrap();
        let socket = folder.path().join("socket");
        let (sender, dropped) = channel();
        serve(&socket, ID.to_owned(), move |request| {
            let answer = match request {
                Request::Ports => Answer::Ports(vec![PORT]),
                Request::Forward { vm: 1, .. } => Answer::Refused("no".to_owned()),
                Request::Forward { .. } | Request::ForwardToOthers { .. } => {
                    let held = Held(sender.clone());
                    return (Answer::Forwarded(PORT), Vec::new(), Some(held));
                }
                Request::Enter => {
                    return (long_answer(), files.lock().unwrap().split_off(0), None);
                }
            };
            (answer, Vec::new(), None)
        })
        .unwrap();
        (folder, socket, dropped)
    }

    /// Sends a line as another program could, and returns what comes back.
    fn say(socket: &Path, line: &[u8]) -> String {
        let mut stream = UnixStream::connect(socket).unwrap();
        stream.write_all(line).unwrap();
        String::from_utf8(receive(&stream, MAX_ANSWER).unwrap_or_default().0).unwrap()
    }

    #[test]
    fn a_session_answers() {
        let (_folder, socket, dropped) = session();
        let ask = |request| ask(&socket, ID, request).unwrap();
        assert_eq!(ask(Request::Ports).answer, Answer::Ports(vec![PORT]));
        let refused = ask(Request::Forward { vm: 1, host: None });
        assert_eq!(refused.answer, Answer::Refused("no".to_owned()));
        assert_eq!(ask(Request::Enter).answer, long_answer());

        // The port stays open as long as the connection.
        let forwarded = ask(Request::Forward {
            vm: 3000,
            host: None,
        });
        assert_eq!(forwarded.answer, Answer::Forwarded(PORT));
        assert!(dropped.recv_timeout(PATIENCE + PATIENCE / 2).is_err());
        drop(forwarded);
        dropped.recv_timeout(PATIENCE).unwrap();
    }

    #[test]
    fn files_are_passed_on() {
        let (mut ours, theirs) = UnixStream::pair().unwrap();
        let (_folder, socket, _) = session_with(vec![theirs.into()]);
        let mut answered = ask(&socket, ID, Request::Enter).unwrap();
        // It is the same.
        UnixStream::from(answered.files.pop().unwrap())
            .write_all(b"hi")
            .unwrap();
        let mut found = [0; 2];
        ours.read_exact(&mut found).unwrap();
        assert_eq!(&found, b"hi");
        // The session has not kept it.
        assert_eq!(ours.read(&mut found).unwrap(), 0);
        let (one, _other) = UnixStream::pair().unwrap();
        assert!(send(&one, Answer::Starting, &[ours.as_fd(); MAX_FILES + 1]).is_err());
    }

    /// Sessions that share ports ask for such things.
    #[test]
    fn nobody_keeps_files_of_older_versions() {
        let (_folder, socket, _) = session();
        let (mut ours, theirs) = UnixStream::pair().unwrap();
        let connection = UnixStream::connect(&socket).unwrap();
        let question =
            serde_json::json!({ "session": ID, "request": { "connection": { "port": 1 } } });
        send(&connection, question, &[theirs.as_fd()]).unwrap();
        drop(theirs);
        let (line, _) = receive(&connection, MAX_ANSWER).unwrap();
        assert_eq!(parse(&line), Some(Answer::Unknown));
        assert_eq!(ours.read(&mut [0]).unwrap(), 0);
    }

    #[test]
    fn nothing_happens_if_nobody_waits_any_more() {
        let folder = tempdir().unwrap();
        let socket = folder.path().join("socket");
        let listener = UnixListener::bind(&socket).unwrap();
        // The session does not answer in time.
        let failure = ask(&socket, ID, Request::Ports).unwrap_err();
        assert_eq!(failure, Failure::Silent);
        let (client, _) = listener.accept().unwrap();
        let answer = |_: &Question| -> (Answer, Vec<OwnedFd>, ()) { panic!("too late") };
        // macOS already refuses to wait for such a connection.
        let _ = handle(client, &answer);
    }

    #[test]
    fn another_session_does_not_answer() {
        let (_folder, socket, dropped) = session();
        for id in ["", "5e56"] {
            let forward = Request::Forward {
                vm: 3000,
                host: None,
            };
            for request in [Request::Ports, forward] {
                let failure = super::ask(&socket, id, request).unwrap_err();
                assert_eq!(failure, Failure::Ended);
            }
        }
        // Nothing was opened.
        assert!(dropped.try_recv().is_err());
    }

    #[test]
    fn other_versions_are_recognised() {
        let (_folder, socket, _) = session();
        let ports = r#"{"version":1,"message":{"session":"5e55","request":"ports"}}"#;
        assert!(say(&socket, format!("{ports}\n").as_bytes()).contains("3001"));
        // Something that is new, but that can be ignored
        let more = ports
            .replace("1,", "1,\"new\":true,")
            .replace("5\",", "5\",\"more\":[],");
        assert!(say(&socket, format!("{more}\n").as_bytes()).contains("3001"));
        let unknown = "{\"version\":1,\"message\":\"unknown\"}\n";
        for other in [
            &ports.replace("1,", "2,"),
            &ports.replace("\"ports\"", r#"{"allow":"example.org"}"#),
            // It does not say which session it means.
            r#"{"version":1,"message":{"request":"ports"}}"#,
            r#"{"version":1}"#,
            "GET / HTTP/1.1",
            "\u{0}",
            "",
        ] {
            assert_eq!(say(&socket, format!("{other}\n").as_bytes()), unknown);
        }

        let folder = tempdir().unwrap();
        let socket = folder.path().join("socket");
        let listener = UnixListener::bind(&socket).unwrap();
        let answers = [
            "{\"version\":2,\"message\":{\"ports\":[]}}\n",
            unknown,
            "{\"version\":1,\"message\":\"later\"}\n",
        ];
        thread::spawn(move || {
            for answer in answers {
                let (mut stream, _) = listener.accept().unwrap();
                receive(&stream, MAX_ANSWER).unwrap();
                stream.write_all(answer.as_bytes()).unwrap();
            }
        });
        for _ in answers {
            let failure = ask(&socket, ID, Request::Ports).unwrap_err();
            assert_eq!(failure, Failure::OtherVersion);
        }
        // The fields of versions that shared ports
        let old =
            r#"{"version":1,"message":{"ports":[{"vm":1,"host":2,"named":1,"exclusive":false}]}}"#;
        let port = Port {
            vm: 1,
            host: 2,
            address: None,
        };
        assert_eq!(parse(old.as_bytes()), Some(Answer::Ports(vec![port])));
        // They must not open the port only for this computer instead.
        let request = |request: Request| serde_json::to_string(&request).unwrap();
        let local = request(Request::Forward {
            vm: 1,
            host: Some(2),
        });
        assert!(serde_json::from_str::<Old>(&local).is_ok(), "{local}");
        let open = request(Request::ForwardToOthers {
            vm: 1,
            host: 2,
            address: Ipv4Addr::UNSPECIFIED,
        });
        assert!(serde_json::from_str::<Old>(&open).is_err(), "{open}");
        // The socket is still there, but nobody listens any more.
        while ask(&socket, ID, Request::Ports).unwrap_err() != Failure::Missing {}
        fs::remove_file(&socket).unwrap();
        let failure = ask(&socket, ID, Request::Ports).unwrap_err();
        assert_eq!(failure, Failure::Missing);
    }

    #[test]
    fn nobody_waits_forever() {
        let folder = tempdir().unwrap();
        let socket = folder.path().join("socket");
        let _listener = UnixListener::bind(&socket).unwrap();
        let begin = Instant::now();
        let failure = ask(&socket, ID, Request::Ports).unwrap_err();
        assert_eq!(failure, Failure::Silent);
        assert!(begin.elapsed() < PATIENCE * 2);

        let (_folder, socket, _) = session();
        // Neither a command that says nothing nor one that says too much gets an answer.
        let silent = UnixStream::connect(&socket).unwrap();
        assert!(receive(&silent, MAX_ANSWER).is_err());
        let mut long = UnixStream::connect(&socket).unwrap();
        let _ = long.write_all(&vec![b' '; MAX_QUESTION + 1]);
        assert!(receive(&long, MAX_ANSWER).is_err());
        // There can be only so many at once.
        let many: Vec<_> = (0..MAX_CONNECTIONS)
            .map(|_| UnixStream::connect(&socket).unwrap())
            .collect();
        assert_eq!(
            ask(&socket, ID, Request::Ports).unwrap_err(),
            Failure::Missing
        );
        drop(many);
        while ask(&socket, ID, Request::Ports).is_err() {
            sleep(Duration::from_millis(1));
        }
    }
}

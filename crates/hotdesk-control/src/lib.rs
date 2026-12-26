//! How commands talk to a running session, over a Unix socket.
//!
//! Sessions of different versions of hotdesk run at once. Each message is a line of JSON with the version of these
//! rules, which only changes if an older program would misunderstand something. A request that a session does not know is
//! answered as such.
//!
//! Whoever can open the socket can ask for everything here. It belongs into a folder that only the user can open, and
//! that no VM can see.

use std::{
    fmt,
    io::{self, BufRead, BufReader, ErrorKind, Read, Write},
    os::unix::net::{UnixListener, UnixStream},
    path::Path,
    sync::Arc,
    thread::{Builder, sleep},
    time::Duration,
};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize, de::DeserializeOwned};

const VERSION: u32 = 1;

/// More than any message needs.
const MAX_MESSAGE: u64 = 64 << 10;

/// More commands than anybody runs at the same time. Further ones are refused.
const MAX_CONNECTIONS: usize = 100;

/// How long the other side may take for a message. Nothing here has to wait for a VM.
const PATIENCE: Duration = Duration::from_secs(2);

const STACK: usize = 256 << 10;

/// A port of the VM that is available on the host.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Port {
    pub vm: u16,
    pub host: u16,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Request {
    /// Which ports are available on the host?
    Ports,
    /// Make a port available until this connection ends. Without a port on the host, the session chooses one.
    Forward { vm: u16, host: Option<u16> },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Answer {
    Ports(Vec<Port>),
    Forwarded(Port),
    /// Not possible, for this reason
    Refused(String),
    /// The question was for another session. The files of one that has ended can get a new owner.
    OtherSession,
    /// This version of hotdesk does not know the request.
    Unknown,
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
/// session with this ID. What `answer` returns besides the
/// answer is dropped when the other side closes the connection.
pub fn serve<T: Send + 'static>(
    socket: &Path,
    id: String,
    answer: impl Fn(&Request) -> (Answer, T) + Send + Sync + 'static,
) -> Result<()> {
    let listener = UnixListener::bind(socket)
        .with_context(|| format!("cannot create the socket {}", socket.display()))?;
    let answer = Arc::new(move |question: &Question| {
        if question.session == id {
            let (answer, value) = answer(&question.request);
            (answer, Some(value))
        } else {
            (Answer::OtherSession, None)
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

fn handle<T>(client: UnixStream, answer: &impl Fn(&Question) -> (Answer, T)) -> io::Result<()> {
    client.set_read_timeout(Some(PATIENCE))?;
    client.set_write_timeout(Some(PATIENCE))?;
    let line = read_line(&client)?;
    let Some(question) = parse(&line) else {
        return send(&client, Answer::Unknown);
    };
    // The value has to live until the end of this function.
    let (answer, _value) = answer(&question);
    send(&client, answer)?;
    client.set_read_timeout(None)?;
    wait_for_end(client);
    Ok(())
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
        send(&connection, Question { session, request })?;
        read_line(&connection)
    };
    let line = exchange().map_err(|error| match error.kind() {
        ErrorKind::WouldBlock | ErrorKind::TimedOut => Failure::Silent,
        _ => Failure::Missing,
    })?;
    match parse(&line) {
        Some(Answer::Unknown) | None => Err(Failure::OtherVersion),
        Some(Answer::OtherSession) => Err(Failure::Ended),
        Some(answer) => Ok(Answered { answer, connection }),
    }
}

fn send<T: Serialize>(mut stream: &UnixStream, message: T) -> io::Result<()> {
    let mut line = serde_json::to_vec(&Message {
        version: VERSION,
        content: Content { message },
    })?;
    line.push(b'\n');
    stream.write_all(&line)
}

fn read_line(stream: &UnixStream) -> io::Result<Vec<u8>> {
    let mut line = Vec::new();
    BufReader::new(stream.take(MAX_MESSAGE)).read_until(b'\n', &mut line)?;
    if line.ends_with(b"\n") {
        Ok(line)
    } else {
        Err(ErrorKind::UnexpectedEof.into())
    }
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
        path::PathBuf,
        sync::mpsc::{Receiver, Sender, channel},
        thread,
        time::Instant,
    };
    use tempfile::{TempDir, tempdir};

    const PORT: Port = Port {
        vm: 3000,
        host: 3001,
    };

    const ID: &str = "5e55";

    /// Says when it is dropped.
    struct Held(Sender<()>);

    impl Drop for Held {
        fn drop(&mut self) {
            let _ = self.0.send(());
        }
    }

    fn session() -> (TempDir, PathBuf, Receiver<()>) {
        let folder = tempdir().unwrap();
        let socket = folder.path().join("socket");
        let (sender, dropped) = channel();
        serve(&socket, ID.to_owned(), move |request| match request {
            Request::Ports => (Answer::Ports(vec![PORT]), None),
            Request::Forward { vm: 1, .. } => (Answer::Refused("no".to_owned()), None),
            Request::Forward { .. } => (Answer::Forwarded(PORT), Some(Held(sender.clone()))),
        })
        .unwrap();
        (folder, socket, dropped)
    }

    /// Sends a line as another program could, and returns what comes back.
    fn say(socket: &Path, line: &[u8]) -> String {
        let mut stream = UnixStream::connect(socket).unwrap();
        stream.write_all(line).unwrap();
        String::from_utf8(read_line(&stream).unwrap_or_default()).unwrap()
    }

    #[test]
    fn a_session_answers() {
        let (_folder, socket, dropped) = session();
        let ask = |request| ask(&socket, ID, request).unwrap();
        assert_eq!(ask(Request::Ports).answer, Answer::Ports(vec![PORT]));
        let refused = ask(Request::Forward { vm: 1, host: None });
        assert_eq!(refused.answer, Answer::Refused("no".to_owned()));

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
                read_line(&stream).unwrap();
                stream.write_all(answer.as_bytes()).unwrap();
            }
        });
        for _ in answers {
            let failure = ask(&socket, ID, Request::Ports).unwrap_err();
            assert_eq!(failure, Failure::OtherVersion);
        }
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
        assert!(read_line(&silent).is_err());
        let limit = usize::try_from(MAX_MESSAGE).unwrap();
        let mut long = UnixStream::connect(&socket).unwrap();
        let _ = long.write_all(&vec![b' '; limit + 1]);
        assert!(read_line(&long).is_err());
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

//! Lets the user run other programs in the VM of a session, as long as its main program runs.

use std::{
    ffi::OsString,
    io::{PipeReader, PipeWriter, pipe},
    mem,
    os::fd::OwnedFd,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, PoisonError},
    thread::sleep,
    time::{Duration, Instant},
};

use anyhow::{Context, Error, Result, anyhow, bail};
use hotdesk_control::{Answer, Answered, Editor, Failure, Reply, Request};
use hotdesk_notice::notice;
use hotdesk_relay::Clients;
use hotdesk_rules::USER;
use hotdesk_ssh::Connection;

use crate::{
    Tools,
    ports::SOCKET,
    running::{Contact, running},
    start::LATER_SOCKET,
};

/// How often to look whether a session is ready
const INTERVAL: Duration = Duration::from_millis(50);

/// The user is told if this takes longer.
const NOTICEABLE: Duration = Duration::from_secs(1);

/// What the session says about its VM
#[derive(Default)]
pub struct Door(Mutex<State>);

#[derive(Default)]
enum State {
    #[default]
    Starting,
    Open {
        answer: Answer,
        /// Everybody who runs a program gets a copy. It ends together with the other side, also if hotdesk is killed.
        end: PipeReader,
        _open: PipeWriter,
        /// Everybody who may run a program has a weak reference.
        places: Arc<()>,
        /// Their connections to the VM. If hotdesk was killed, there can be one without a place.
        clients: Clients,
        max: usize,
    },
    Closed,
}

impl Door {
    /// From now on, up to `max` other programs can run at the same time, and get this answer. `clients` are their
    /// connections to the VM.
    pub fn open(&self, answer: Answer, clients: Clients, max: usize) -> Result<()> {
        let (end, open) = pipe()?;
        self.set(State::Open {
            answer,
            end,
            _open: open,
            places: Arc::default(),
            clients,
            max,
        });
        Ok(())
    }

    /// Ends all of the other programs. Does not wait for them.
    pub fn close(&self) {
        self.set(State::Closed);
    }

    fn set(&self, state: State) {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner) = state;
    }

    /// For whoever wants to run another program in the VM.
    pub fn answer(&self) -> Reply {
        let state = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        match &*state {
            State::Starting => Answer::Starting.into(),
            State::Open {
                answer,
                end,
                places,
                clients,
                max,
                ..
            } => {
                // With an editor, each has two that stay.
                let programs = clients.number() / 2;
                if Arc::weak_count(places).max(programs) >= *max {
                    let reason =
                        format!("already runs {max} other programs, and more are not possible");
                    return Answer::Refused(reason).into();
                }
                match end.try_clone() {
                    Ok(end) => Reply {
                        answer: answer.clone(),
                        file: Some(end.into()),
                        kept: Some(Box::new(Arc::downgrade(places))),
                    },
                    Err(error) => Answer::Refused(error.to_string()).into(),
                }
            }
            State::Closed => Answer::Refused("is already ending".to_owned()).into(),
        }
    }
}

/// What somebody needs who wants to run a program in the VM of a session
pub struct Entrance {
    pub connection: Connection,
    /// The folder of the project, which is the same in the VM
    pub project: PathBuf,
    /// Those of the session, without those of its agent. They can contain secrets.
    pub variables: Vec<(String, OsString)>,
    /// How files of the VM open on the host
    pub editor: Option<Editor>,
    /// The folder of the session on the host, which no VM can see
    pub folder: PathBuf,
    /// Can be read once the session ends.
    pub end: OwnedFd,
    /// The session counts this program as long as this is open.
    pub place: Answered,
}

impl Contact {
    /// Waits until the VM is ready. Fails if the session ends. `cache` is the folder for everything that hotdesk stores.
    pub fn enter(&self, cache: &Path, tools: &Tools) -> Result<Entrance> {
        let start = Instant::now();
        let mut is_told = false;
        let mut has_socket = false;
        loop {
            match self.ask(Request::Enter) {
                Ok(mut answered) => match mem::replace(&mut answered.answer, Answer::Starting) {
                    Answer::Entered {
                        project,
                        variables,
                        editor,
                    } => {
                        let end = answered.files.pop();
                        return Ok(Entrance {
                            connection: Connection {
                                ssh: tools.ssh.clone(),
                                connect: tools.connect.clone(),
                                socket: self.folder.join(LATER_SOCKET),
                                greeting: None,
                                user: USER.into(),
                            },
                            project: project.into(),
                            variables,
                            editor,
                            folder: self.folder.clone(),
                            end: end.context("the session has not said when it ends")?,
                            place: answered,
                        });
                    }
                    Answer::Starting => {}
                    Answer::Refused(reason) => {
                        bail!("the session '{}' {reason}", self.session.name)
                    }
                    _ => return Err(self.explain(Failure::OtherVersion)),
                },
                Err(Failure::Missing) if !self.is_running(cache) => {
                    return Err(self.explain(Failure::Ended));
                }
                // It creates the socket shortly before its VM starts. Older versions have none. Nobody may listen in the
                // first moment, but after that, something is wrong.
                Err(Failure::Missing) if !has_socket && !self.session.id.is_empty() => {
                    has_socket = self.folder.join(SOCKET).exists();
                }
                Err(failure) => return Err(self.explain(failure)),
            }
            if !is_told && start.elapsed() > NOTICEABLE {
                is_told = true;
                notice(format!(
                    "waiting for the session '{}', which is still starting",
                    self.session.name
                ));
            }
            sleep(INTERVAL);
        }
    }

    /// `cache` is the folder for everything that hotdesk stores.
    pub fn is_running(&self, cache: &Path) -> bool {
        let sessions = running(cache).sessions;
        sessions.iter().any(|one| one.session.id == self.session.id)
    }

    fn explain(&self, failure: Failure) -> Error {
        anyhow!("the session '{}' {failure}", self.session.name)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs::File, io::Read};

    #[test]
    fn a_session_can_only_be_entered_while_it_runs() {
        let door = Door::default();
        assert_eq!(door.answer().answer, Answer::Starting);
        let expected = Answer::Entered {
            project: "/project".into(),
            variables: vec![("A".to_owned(), "b".into())],
            editor: None,
        };
        door.open(expected.clone(), Clients::default(), 2).unwrap();
        let first = door.answer();
        assert_eq!(first.answer, expected);
        // Everybody has their own, until there are too many.
        let second = door.answer();
        assert_eq!(second.answer, expected);
        let third = door.answer();
        assert!(matches!(third.answer, Answer::Refused(_)) && third.file.is_none());
        drop(second);
        assert_eq!(door.answer().answer, expected);
        door.close();
        assert_eq!(File::from(first.file.unwrap()).read(&mut [0]).unwrap(), 0);
        let late = door.answer();
        assert!(matches!(late.answer, Answer::Refused(_)) && late.file.is_none());
    }
}

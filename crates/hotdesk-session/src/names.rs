//! What a session needs from the others, so that all of their names work in the browser

use std::{
    fmt::Display,
    os::fd::BorrowedFd,
    path::PathBuf,
    sync::mpsc::channel,
    thread::{self, Builder},
    time::Duration,
};

use hotdesk_control::{Answer, Failure, Port, Request};
use hotdesk_names::url;
use hotdesk_ports::{Others, Refusal, Shared};
use hotdesk_running::Session;

use crate::{ports::Contact, running};

/// The sessions that run at the moment of a question
#[derive(Clone)]
pub struct Sessions {
    /// The folder for everything that hotdesk stores
    pub cache: PathBuf,
    /// The ID of this session
    pub id: String,
}

impl Sessions {
    /// The name of the other session that uses this port of the host, if it answers in time.
    pub fn owner(&self, port: u16, limit: Duration) -> Option<String> {
        let (sender, found) = channel();
        let this = self.clone();
        let find = move || {
            let mut sessions = running(&this.cache).sessions;
            sessions.retain(|one| one.session.id != this.id);
            let _ = sender.send(owner(&sessions, port));
        };
        Builder::new().spawn(find).ok()?;
        found.recv_timeout(limit).ok()?
    }

    /// Lets the session for which this is true take a connection.
    fn give(
        &self,
        is_meant: impl Fn(&Session) -> bool,
        missing: String,
        request: Request,
        client: BorrowedFd,
    ) -> Result<(), Refusal> {
        let sessions = running(&self.cache).sessions;
        let contact = sessions.iter().find(|one| is_meant(&one.session));
        let contact = contact.ok_or(Refusal::Missing(missing))?;
        let explain = |text: &dyn Display| format!("the session '{}' {text}", contact.session.name);
        let answer = contact.ask_with(request, &[client]);
        match answer.map(|answered| answered.answer) {
            Ok(Answer::Taken) => Ok(()),
            Ok(Answer::Refused(reason)) => Err(Refusal::Missing(reason)),
            Ok(Answer::Full) => Err(Refusal::Full(explain(&"has too many connections"))),
            Ok(_) => Err(Refusal::Missing(explain(&Failure::OtherVersion))),
            Err(failure @ (Failure::Silent | Failure::Missing)) => {
                Err(Refusal::Unavailable(explain(&failure)))
            }
            Err(failure) => Err(Refusal::Missing(explain(&failure))),
        }
    }
}

impl Others for Sessions {
    fn id(&self) -> &str {
        &self.id
    }

    fn hand_over(&self, name: &str, port: u16, client: BorrowedFd) -> Result<(), Refusal> {
        let is_meant = |session: &Session| session.name == name;
        let missing = format!("there is no session '{name}'");
        self.give(is_meant, missing, Request::Connection { port }, client)
    }

    fn give_back(&self, id: &str, port: u16, client: BorrowedFd) -> Result<(), Refusal> {
        let is_meant = |session: &Session| session.id == id;
        let missing = "the session has ended".to_owned();
        self.give(is_meant, missing, Request::Return { port }, client)
    }

    fn share(&self, port: u16) -> Option<Shared> {
        let sessions = running(&self.cache).sessions;
        let others = sessions.iter().filter(|one| one.session.id != self.id);
        others.into_iter().find_map(|contact| {
            let answered = contact.ask(Request::Listeners { port }).ok()?;
            let Answer::Listeners { number, owner } = answered.answer else {
                return None;
            };
            Shared::receive(owner, answered.files, number)
        })
    }

    fn addresses(&self) -> Vec<String> {
        let sessions = running(&self.cache).sessions;
        let ports = ports(&sessions);
        let addresses = |(contact, ports): (&Contact, Result<Vec<Port>, _>)| {
            let named = ports.unwrap_or_default().into_iter();
            let named = named.filter_map(|port| port.named);
            named
                .map(|port| url(&contact.session.name, port))
                .collect::<Vec<_>>()
        };
        sessions.iter().zip(ports).flat_map(addresses).collect()
    }
}

/// The name of the session that uses this port of the host. If the first one has ended, another one can still have its name
/// there.
pub fn owner(sessions: &[Contact], port: u16) -> Option<String> {
    let ports = ports(sessions);
    let find = |uses: fn(&Port) -> Option<u16>| {
        let mut all = sessions.iter().zip(&ports);
        let found = all.find(|(_, ports)| {
            let mut ports = ports.iter().flatten();
            ports.any(|one| uses(one) == Some(port))
        });
        found.map(|(contact, _)| contact.session.name.clone())
    };
    find(|port| Some(port.host)).or_else(|| find(|port| port.named))
}

/// The ports of each of these sessions. One that does not answer takes a while, but only once.
pub fn ports(sessions: &[Contact]) -> Vec<Result<Vec<Port>, Failure>> {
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

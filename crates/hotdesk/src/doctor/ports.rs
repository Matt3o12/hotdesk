//! The ports of the running sessions, and those that the next one would get.

use std::{collections::BTreeMap, path::Path, thread};

use hotdesk_control::{Answer, Failure, Request};
use hotdesk_notice::printable;
use hotdesk_ports::preview;

use super::{Report, Status};

/// `wanted` are the ports in the configuration, each with its name there. Uses them for a moment to find out whether they
/// are free, and waits for sessions that do not answer.
pub fn check(cache: &Path, wanted: &BTreeMap<u16, String>, report: &mut Report) {
    let sessions = hotdesk_session::running(cache).sessions;
    let answers: Vec<_> = thread::scope(|scope| {
        let ask = |one| scope.spawn(move || hotdesk_session::Contact::ask(one, Request::Ports));
        let threads: Vec<_> = sessions.iter().map(ask).collect();
        let answers = threads.into_iter().map(|thread| thread.join().ok());
        answers.collect()
    });
    let mut owners = BTreeMap::new();
    for (contact, answer) in sessions.iter().zip(answers) {
        let session = &contact.session;
        match answer {
            Some(Ok(answered)) => {
                if let Answer::Ports(ports) = answered.answer {
                    owners.extend(ports.into_iter().map(|port| (port.host, &session.name)));
                }
            }
            Some(Err(Failure::Silent)) => {
                let who = format!("the session '{}' in {}", session.name, session.project);
                let text = format!(
                    "{} runs, but does not answer. 'hotdesk forward' cannot use it",
                    printable(&who)
                );
                report.add(Status::Warning, "sessions", text);
            }
            // It has just ended, or it is of another version, which is fine.
            _ => {}
        }
    }

    let numbers: Vec<_> = wanted.keys().copied().collect();
    for ((port, name), found) in wanted.iter().zip(preview(&numbers)) {
        match found {
            Ok(free) if free == *port => {}
            Ok(free) => {
                let owner = match owners.get(port) {
                    Some(session) => format!("the session '{session}'"),
                    None => "another program".to_owned(),
                };
                let text = format!(
                    "port {port} on this computer, '{name}' in the configuration, is used by {owner}. The next \
                     session gets {free} instead"
                );
                report.add(Status::Info, "ports", text);
            }
            Err(error) => {
                let text = format!("'{name}' in the configuration has no effect: {error:#}");
                report.add(Status::Warning, "ports", text);
            }
        }
    }
}

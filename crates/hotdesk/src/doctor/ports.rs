//! The ports of the running sessions, and those that the next one would get.

use std::{collections::BTreeMap, path::Path};

use hotdesk_control::Failure;
use hotdesk_notice::printable;
use hotdesk_ports::is_free;

use super::{Report, Status};

/// `wanted` are the ports in the configuration, each with its name there. Uses them for a moment to find out whether they
/// are free, and waits for sessions that do not answer.
pub fn check(cache: &Path, wanted: &BTreeMap<u16, String>, report: &mut Report) {
    let sessions = hotdesk_session::running(cache).sessions;
    let mut owners = BTreeMap::new();
    for (contact, answer) in sessions.iter().zip(hotdesk_session::ports(&sessions)) {
        let session = &contact.session;
        match answer {
            Ok(ports) => owners.extend(ports.into_iter().map(|port| (port.host, session))),
            Err(Failure::Silent) => {
                let who = format!("the session '{}' in {}", session.name, session.project);
                let text = format!(
                    "{} runs, but does not answer. 'hotdesk forward' cannot use it",
                    printable(&who)
                );
                report.add(Status::Warning, "sessions", text);
            }
            // It has just ended, or it is of another version, which is fine.
            Err(_) => {}
        }
    }
    for (port, name) in wanted.iter().filter(|(port, _)| !is_free(**port)) {
        let reason = match owners.get(port) {
            Some(session) => format!("used by the session '{}'", printable(&session.name)),
            None if *port < 1024 => "used by another program, or needs special rights".to_owned(),
            None => "used by another program".to_owned(),
        };
        let text = format!(
            "port {port} on this computer, '{name}' in the configuration, is {reason}. The next session gets \
             another one"
        );
        report.add(Status::Info, "ports", text);
    }
}

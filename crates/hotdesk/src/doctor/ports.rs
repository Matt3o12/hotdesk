//! The ports of the running sessions, and those that the next one would get.

use std::{collections::BTreeMap, path::Path};

use hotdesk_control::{Failure, Port};
use hotdesk_names::url;
use hotdesk_notice::printable;
use hotdesk_ports::preview;
use hotdesk_session::Contact;

use super::{Report, Status};

/// `wanted` are the ports in the configuration, each with its name there. Uses them for a moment to find out whether they
/// are free, and waits for sessions that do not answer.
pub fn check(cache: &Path, wanted: &BTreeMap<u16, String>, report: &mut Report) {
    let sessions = hotdesk_session::running(cache).sessions;
    let mut ports = Vec::new();
    for (contact, answer) in sessions.iter().zip(hotdesk_session::ports(&sessions)) {
        let session = &contact.session;
        match answer {
            Ok(found) => ports.extend(found.into_iter().map(|port| (contact, port))),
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
    // The first session can have ended, and the others only have their names there.
    let named = ports
        .iter()
        .filter_map(|(one, port)| Some((port.named?, *one)));
    let mut owners: BTreeMap<_, _> = named.collect();
    owners.extend(ports.iter().map(|(one, port)| (port.host, *one)));
    check_names(&ports, &owners, report);

    let numbers: Vec<_> = wanted.keys().copied().collect();
    for ((port, name), found) in wanted.iter().zip(preview(&numbers)) {
        match found {
            Ok(free) if free == *port => {}
            Ok(free) => {
                let owner = describe(owners.get(port));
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

fn describe(owner: Option<&&Contact>) -> String {
    match owner {
        Some(contact) => format!("the session '{}'", printable(&contact.session.name)),
        None => "another program".to_owned(),
    }
}

/// Finds names that lead somewhere else than to the port with the same number in the VM of their session.
fn check_names(ports: &[(&Contact, Port)], owners: &BTreeMap<u16, &Contact>, report: &mut Report) {
    for (contact, port) in ports {
        // Without a name, the owner of the port still gets everything there.
        if port.exclusive || port.host == port.vm || port.named == Some(port.vm) {
            continue;
        }
        let owner = owners.get(&port.vm);
        // If nobody has it, the user has chosen another one.
        let is_used = || matches!(preview(&[port.vm])[..], [Ok(free)] if free != port.vm);
        if owner.is_none() && !is_used() {
            continue;
        }
        let name = printable(&contact.session.name);
        let instead = match port.named {
            Some(named) => format!("{} does", url(&name, named)),
            None => format!(
                "Its version of hotdesk has no names, but localhost:{} leads to it",
                port.host
            ),
        };
        let text = format!(
            "{} does not lead to the session '{name}', because {} uses this port. {instead}",
            url(&name, port.vm),
            describe(owner)
        );
        report.add(Status::Warning, "ports", text);
    }
}

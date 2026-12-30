//! The command that makes a port of a running session available on this computer.

use std::{num::NonZeroU16, path::Path};

use anyhow::{Result, anyhow, bail};
use hotdesk_control::{Answer, Failure, Request};
use hotdesk_notice::notice;
use hotdesk_session::{owner, url};

use crate::{cli::Forwarding, sessions::choose};

/// Returns when the session has ended.
pub fn command(port: Forwarding, name: Option<&str>, cache: &Path, home: &Path) -> Result<()> {
    let sessions = hotdesk_session::running(cache).sessions;
    let contact = choose(&sessions, name, home)?;
    contact
        .session
        .log
        .iter()
        .for_each(|log| hotdesk_log::join_session(log));
    let name = &contact.session.name;
    let chosen = port.host.map(NonZeroU16::get);
    let vm = port.vm.get();
    let address = port.address;
    let request = match (chosen, address) {
        (Some(host), Some(address)) => Request::ForwardToOthers { vm, host, address },
        _ => Request::Forward { vm, host: chosen },
    };
    let explain = |failure: Failure| anyhow!("the session '{name}' {failure}");
    let answered = contact.ask(request).map_err(explain)?;
    match &answered.answer {
        // Never say anything else about who can reach it.
        Answer::Forwarded(port) if port.address == address => {
            if let Some(address) = address {
                let place = if address.is_unspecified() {
                    "all IPv4 addresses".to_owned()
                } else {
                    format!("the address {address}")
                };
                notice(format!(
                    "anyone on the network can use this server in the VM now, with port {} on {place} of this computer",
                    port.host
                ));
            }
            let other = if chosen.is_some() || port.host == port.vm {
                String::new()
            } else {
                let user = owner(&sessions, port.vm);
                // It can also be another port of this one.
                let user = user.filter(|user| user != name);
                let user = user.map(|user| format!(", which the session '{user}' uses"));
                format!(", not as localhost:{}{}", port.vm, user.unwrap_or_default())
            };
            notice(format!(
                "port {} of the session '{name}' is available as localhost:{}{other}, and for browsers as {}. Ctrl-C ends this",
                port.vm,
                port.host,
                url(name, port.host)
            ));
        }
        Answer::Refused(reason) => match chosen.and_then(|port| owner(&sessions, port)) {
            Some(user) if user != *name => bail!("{reason}, by the session '{user}'"),
            _ => bail!("{reason}"),
        },
        _ => return Err(explain(Failure::OtherVersion)),
    }
    answered.wait();
    notice(format!("the session '{name}' has ended"));
    Ok(())
}

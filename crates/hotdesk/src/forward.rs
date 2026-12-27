//! The command that makes a port of a running session available on this computer.

use std::{num::NonZeroU16, path::Path};

use anyhow::{Result, anyhow, bail};
use hotdesk_control::{Answer, Failure, Request};
use hotdesk_names::url;
use hotdesk_notice::notice;
use hotdesk_session::owner;

use crate::{cli::Forwarding, sessions::choose};

/// Returns when the session has ended.
pub fn command(
    port: Forwarding,
    exclusive: bool,
    name: Option<&str>,
    cache: &Path,
    home: &Path,
) -> Result<()> {
    let sessions = hotdesk_session::running(cache).sessions;
    let contact = choose(&sessions, name, home)?;
    let name = &contact.session.name;
    let chosen = port.host.map(NonZeroU16::get);
    let request = Request::Forward {
        vm: port.vm.get(),
        host: chosen,
        exclusive,
    };
    let explain = |failure: Failure| anyhow!("the session '{name}' {failure}");
    let answered = contact.ask(request).map_err(explain)?;
    match &answered.answer {
        Answer::Forwarded(port) => {
            let other = if chosen.is_some() || port.host == port.vm {
                String::new()
            } else {
                let user = owner(&sessions, port.vm);
                let user = user.map(|user| format!(", which the session '{user}' uses"));
                format!(", not as localhost:{}{}", port.vm, user.unwrap_or_default())
            };
            // Older versions have none.
            let browsers = port.named.map(|named| url(name, named));
            let browsers = browsers.map(|url| format!(", and for browsers as {url}"));
            notice(format!(
                "port {} of the session '{name}' is available as localhost:{}{other}{}. Ctrl-C ends this",
                port.vm,
                port.host,
                browsers.unwrap_or_default()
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

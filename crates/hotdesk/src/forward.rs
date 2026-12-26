//! The command that makes a port of a running session available on this computer.

use std::{env, num::NonZeroU16, path::Path};

use anyhow::{Context, Result, anyhow, bail};
use hotdesk_control::{Answer, Failure, Request};
use hotdesk_folders::real;
use hotdesk_names::url;
use hotdesk_notice::notice;
use hotdesk_session::{Contact, owner};

use crate::{cli::Forwarding, projects, question::with_terminal};

/// Returns when the session has ended.
pub fn command(
    port: Forwarding,
    exclusive: bool,
    name: Option<&str>,
    cache: &Path,
    home: &Path,
) -> Result<()> {
    let sessions = hotdesk_session::running(cache).sessions;
    let contact = match name {
        Some(name) => {
            let found = sessions.iter().find(|one| one.session.name == name);
            found.with_context(|| match &names(&sessions)[..] {
                [] => format!("there is no session '{name}', and no other one runs either"),
                names => format!(
                    "there is no session '{name}'. Running are: {}",
                    names.join(", ")
                ),
            })?
        }
        None => find(&sessions, home)?,
    };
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

fn names(sessions: &[Contact]) -> Vec<&str> {
    let names = sessions.iter().map(|one| one.session.name.as_str());
    names.collect()
}

/// The session of the current project. Asks if there are several.
fn find<'a>(sessions: &'a [Contact], home: &Path) -> Result<&'a Contact> {
    let current = env::current_dir().context("cannot use the current folder")?;
    let current = real(&current);
    let project = projects::root(&current, home);
    let found = sessions.iter();
    let found: Vec<_> = found
        .filter(|one| one.session.project == project.to_string_lossy())
        .collect();
    let names: Vec<_> = found.iter().map(|one| one.session.name.as_str()).collect();
    match &found[..] {
        [] => bail!(
            "no session of {} is running. 'hotdesk list' shows the others, and --vm chooses one of them",
            project.display()
        ),
        [one] => Ok(one),
        _ => {
            let question = ["Several sessions of this project are running. Which one?".to_owned()];
            let Some(chosen) = with_terminal(|terminal| terminal.choose(&question, &names)) else {
                bail!(
                    "several sessions of this project are running, and --vm chooses one of them: {}",
                    names.join(", ")
                );
            };
            let chosen = chosen?;
            let mut found = found.into_iter();
            found
                .find(|one| one.session.name == chosen)
                .context("nothing was chosen")
        }
    }
}

//! What a start does not check, but what often is the reason if a session is of no use: disk space, logins and the
//! network. None of this stops a session.

use std::{env, path::Path, time::Duration};

use hotdesk_agent_account::{Account, Address, Api};
use hotdesk_config::BuiltIn;
use hotdesk_disk::free_space;
use hotdesk_notice::size;

use super::{Report, Status};
use crate::known_agents::facts;

/// The first session of a version copies the system, which is 1.3 GB. A dev shell with two common languages adds 0.6 GB,
/// larger ones several times that, and what it downloads needs space at the same time. The rest is for the
/// session itself.
const ENOUGH_SPACE: u64 = 5_000_000_000;

/// Longer than a slow network needs, and short enough to wait for
const LIMIT: Duration = Duration::from_secs(5);

/// Replaces the usual addresses of the agents' APIs, so that tests do not need the internet. Sessions ignore it.
const SERVER: &str = "HOTDESK_DOCTOR_SERVER";

/// Everything that hotdesk stores and that can become large is in `cache`: caches, dev shells and running sessions.
pub fn check_space(cache: &Path, report: &mut Report) {
    // It is only created by the first session.
    let folder = cache.ancestors().find(|folder| folder.exists());
    if let Some(Ok(free)) = folder.map(free_space) {
        let (status, text) = space(free, cache);
        report.add(status, "disk space", text);
    }
}

fn space(free: u64, cache: &Path) -> (Status, String) {
    let (free_size, cache) = (size(free), cache.display());
    if free < ENOUGH_SPACE {
        let text = format!(
            "only {free_size} free for {cache}. With less than {}, a new session or dev shell can fail",
            size(ENOUGH_SPACE)
        );
        (Status::Warning, text)
    } else {
        (Status::Ok, format!("{free_size} free for {cache}"))
    }
}

/// Only if there is a terminal, and something in a session may need a dialog: pasting or the editor. The terminal is asked,
/// but nothing stays on the screen.
pub fn check_terminal(pastes: bool, edits: bool, report: &mut Report) {
    const TOPIC: &str = "terminal";
    if !pastes && !edits {
        return;
    }
    match hotdesk_dialog::check() {
        Some(true) => report.add(Status::Ok, TOPIC, "can show dialogs"),
        Some(false) => {
            let mut text = "this one cannot show dialogs. In a session, ".to_owned();
            if pastes {
                text.push_str(
                    "only files from folders that the VM can read, or that the configuration allows, can be pasted",
                );
            }
            if pastes && edits {
                text.push_str(", and ");
            }
            if edits {
                text.push_str("programs use the editor in the VM instead of yours");
            }
            report.add(Status::Info, TOPIC, text);
        }
        None => {}
    }
}

/// Says whether there is a login. It cannot know whether the login still works.
pub fn check_login(account: &Account, topic: &str, report: &mut Report) {
    if account.has_login {
        report.add(Status::Ok, topic, "has a login");
    } else if account.api != Api::Cloud {
        // Not looked for, because the Mac could ask the user for permission.
        let keychain = if cfg!(target_os = "macos") {
            ". One in the Keychain of this Mac does not work in a VM"
        } else {
            ""
        };
        let text = format!("has no login yet. The agent asks for it in the VM{keychain}");
        report.add(Status::Info, topic, text);
    }
}

/// Connects to the server of each profile, which starts this agent. Several can have the same.
pub fn check_network(profiles: &[(String, BuiltIn, Api)], report: &mut Report) {
    const TOPIC: &str = "network";
    let other = env::var(SERVER).ok().map(|url| Address::from_url(&url));
    if other == Some(None) {
        let text = format!("{SERVER} is not the address of a server");
        return report.add(Status::Warning, TOPIC, text);
    }
    let other = other.flatten();
    let mut servers: Vec<(Address, Vec<&str>)> = Vec::new();
    for (profile, agent, api) in profiles {
        let facts = facts(*agent);
        let variable = facts.server_variables.join(" or ");
        let address = match api {
            Api::Usual => other.clone().unwrap_or_else(|| (facts.usual_address)()),
            Api::At(address) => address.clone(),
            // Others are responsible for the first. The user is warned about the second if it looks like a mistake.
            Api::Cloud | Api::InVm => continue,
            Api::NotAscii => {
                let text = format!(
                    "the server in {variable} was not checked, because its name is not ASCII (profile {profile})"
                );
                report.add(Status::Info, TOPIC, text);
                continue;
            }
            Api::Unusable => {
                let text = format!("{variable} is not the address of a server (profile {profile})");
                report.add(Status::Warning, TOPIC, text);
                continue;
            }
        };
        match servers.iter_mut().find(|(other, _)| *other == address) {
            Some((_, profiles)) => profiles.push(profile),
            None => servers.push((address, vec![profile])),
        }
    }
    let addresses = servers.iter();
    let addresses: Vec<_> = addresses
        .map(|(address, _)| (address.host.as_str(), address.port))
        .collect();
    let results = hotdesk_proxy::check(&addresses, LIMIT);
    for ((address, profiles), result) in servers.iter().zip(results) {
        let word = if profiles.len() == 1 {
            "profile"
        } else {
            "profiles"
        };
        let server = format!("{address} ({word} {})", profiles.join(", "));
        match result {
            Ok(()) => report.add(Status::Ok, TOPIC, format!("{server} can be reached")),
            Err(reason) => {
                let text = format!("{server} cannot be reached: {reason}");
                report.add(Status::Warning, TOPIC, text);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn little_space_is_a_warning() {
        let check = |free| space(free, Path::new("/cache"));
        let (status, text) = check(ENOUGH_SPACE);
        assert!(status == Status::Ok && text == "5.0GB free for /cache");
        let (status, text) = check(ENOUGH_SPACE - 1);
        assert!(status == Status::Warning && text.starts_with("only 4.9GB free for /cache."));
    }
}

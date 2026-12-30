//! Whether hotdesk and the system for VMs are up to date. The internet is not needed for this.

use hotdesk_running::Session;

use super::{Report, Status};
use crate::{
    date::Date,
    settings::Settings,
    system::{Fixed, fixed, id, missing, systems},
    version::{OLD, too_old},
};

const TOPIC: &str = "updates";

pub fn check_hotdesk(report: &mut Report) {
    report.warnings(TOPIC, too_old(OLD));
}

/// `is_on` is the user's setting.
pub fn check_system(is_on: bool, settings: &Settings, report: &mut Report) {
    match fixed(is_on, settings) {
        Some(Fixed::OwnImage) => {
            let text = "the system of the VMs gets no updates, because HOTDESK_IMAGE is set";
            report.add(Status::Info, TOPIC, text);
        }
        Some(Fixed::SwitchedOff) => {
            let text = "the system of the VMs gets no updates, because image-updates is off";
            report.add(Status::Info, TOPIC, text);
        }
        None => {}
    }
    let current = systems(is_on, settings).and_then(|systems| {
        let Some(systems) = systems else {
            return Ok(None);
        };
        let state = systems.state()?;
        if let Some(error) = &state.error {
            let text = format!(
                "the last update of the VMs' system has failed: {error}. Sessions use the one from before. 'hotdesk \
                 update' tries it again"
            );
            report.add(Status::Warning, TOPIC, text);
        }
        if state.is_paused() {
            let text = "the system of the VMs gets no security updates, because you have rolled back one. 'hotdesk \
                        update' installs them again";
            report.add(Status::Warning, TOPIC, text);
        } else if let Some(text) = missing(&state) {
            report.add(Status::Warning, TOPIC, text);
        } else if let (None, Some(checked)) = (&state.error, state.checked) {
            let text = format!(
                "the system of the VMs has the security updates from {}",
                Date::of(checked)
            );
            report.add(Status::Ok, TOPIC, text);
        }
        systems.current()
    });
    match current {
        Ok(system) => {
            let disk = system.map(|system| system.disk);
            check_sessions(&id(settings, disk.as_deref()), settings, report);
        }
        Err(error) => report.add(Status::Warning, TOPIC, format!("{error:#}")),
    }
}

/// `new` stands for what a new session would get.
fn check_sessions(new: &str, settings: &Settings, report: &mut Report) {
    let sessions = hotdesk_session::running(&settings.cache).sessions;
    let sessions = sessions.iter().map(|contact| &contact.session);
    // Those of older versions do not say what they use.
    let is_other = |session: &&Session| !session.system.is_empty() && session.system != new;
    for session in sessions.filter(is_other) {
        let text = format!(
            "the session '{}' in {} has another system or kernel than a new one would get. To get updates, end it and \
             start a new one",
            session.name, session.project
        );
        // Line breaks would look like the text of doctor itself.
        report.add(
            Status::Warning,
            "sessions",
            hotdesk_notice::printable(&text),
        );
    }
}

//! The system for VMs: which one a session gets, and what keeps it up to date.

use std::{
    path::{Path, PathBuf},
    process::Command,
};

use anyhow::Result;
use hotdesk_background::run_in_background;
use hotdesk_notice::notice;
use hotdesk_system::{State, System, Systems, Worry};

use crate::{configuration::Configuration, date::Date, settings::Settings, version};

/// Why hotdesk does not update the system
pub enum Fixed {
    OwnImage,
    /// With the setting
    SwitchedOff,
}

/// Nothing if hotdesk updates it.
pub fn fixed(is_on: bool, settings: &Settings) -> Option<Fixed> {
    if settings.has_own_image {
        Some(Fixed::OwnImage)
    } else {
        (!is_on).then_some(Fixed::SwitchedOff)
    }
}

/// The updated systems, if sessions with these settings use them
pub fn systems(is_on: bool, settings: &Settings) -> Result<Option<Systems>> {
    if fixed(is_on, settings).is_some() {
        return Ok(None);
    }
    Systems::new(&settings.cache, &settings.image).map(Some)
}

/// The disk with an updated system for a new session. Otherwise, it gets that of the image.
pub fn disk(configuration: &Configuration, settings: &Settings) -> Option<PathBuf> {
    let find = || match systems(configuration.image_updates.value, settings)? {
        Some(systems) => systems.for_session(),
        None => Ok(None),
    };
    // The image still works.
    let system = find().unwrap_or_else(|error| {
        notice(format!(
            "cannot use the last update of the VM's system: {error:#}"
        ));
        None
    });
    system.map(|system| system.disk)
}

/// Stands for the kernel and the system of a session, to compare them. `disk` is that of an updated system.
pub fn id(settings: &Settings, disk: Option<&Path>) -> String {
    let system = disk.unwrap_or(&settings.image);
    format!("{} {}", settings.kernel.display(), system.display())
}

/// Tells the user at the start of a session if security updates are missing for long.
pub fn warn(configuration: &Configuration, settings: &Settings) {
    let systems = systems(configuration.image_updates.value, settings);
    let state = systems
        .ok()
        .flatten()
        .and_then(|systems| systems.state().ok());
    match state.as_ref().and_then(State::worry) {
        Some(Worry::Failing(error)) => notice(format!(
            "the system of the VMs has got no security updates for more than a week, because they fail: {error}. \
             'hotdesk update' tries it again"
        )),
        Some(Worry::Paused) => notice(
            "the system of the VMs has got no security updates for more than a week, because you have rolled back \
             one. 'hotdesk update' installs them again",
        ),
        None => {}
    }
    if let Some(text) = version::too_old(version::VERY_OLD) {
        notice(text);
    }
}

/// Looks for updates for later sessions if it is time for that.
pub fn update_in_background(configuration: &Configuration, settings: &Settings) -> Result<()> {
    if let Some(systems) = systems(configuration.image_updates.value, settings)?
        && systems.is_due()?
    {
        let mut command = Command::new(&settings.update_system);
        command.args(settings.updater().arguments());
        run_in_background(command)?;
    }
    Ok(())
}

/// Deletes systems and images that nobody uses any more.
pub fn clean(cache: &Path) -> Result<()> {
    hotdesk_system::clean(cache)?;
    hotdesk_session::clean_templates(cache)
}

/// Which updates are missing, although the last attempt has succeeded
pub fn missing(state: &State) -> Option<String> {
    let names = state.held.join(", ");
    (!names.is_empty()).then(|| format!("these security updates need a newer hotdesk: {names}"))
}

/// How to call a system for the user
pub fn describe(system: Option<&System>) -> String {
    match system {
        Some(system) => format!(
            "the system with the security updates from {}",
            Date::of(system.date)
        ),
        None => "the system that came with hotdesk".to_owned(),
    }
}

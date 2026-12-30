//! `hotdesk update`: brings the system for VMs and the installed agents up to date, or goes back to an older system.

use anyhow::{Result, bail, ensure};
use hotdesk_config::{Agent as Choice, BuiltIn};
use hotdesk_notice::notice;
use hotdesk_release::Wanted;
use hotdesk_session::{Outcome, Signals};
use hotdesk_system::{Cause, Systems};
use hotdesk_update_system::Updated;
use tracing::warn;

use crate::{
    agent::{self, NEWEST},
    configuration::{global_file, read_global},
    settings::Settings,
    system::{Fixed, describe, fixed, missing},
};

pub fn command(is_rollback: bool, settings: &Settings) -> Result<Outcome> {
    let global = read_global(&settings.home)?;
    let is_on = global.image_updates.unwrap_or(true);
    let fixed = fixed(is_on, settings).map(|fixed| match fixed {
        Fixed::OwnImage => "HOTDESK_IMAGE is set".to_owned(),
        Fixed::SwitchedOff => {
            let file = global_file(&settings.home);
            let file = file.map(|file| format!(" in {}", file.display()));
            format!("image-updates is off{}", file.unwrap_or_default())
        }
    });
    if is_rollback {
        if let Some(reason) = fixed {
            bail!("sessions do not use updates of the system, because {reason}");
        }
        roll_back(settings)?;
        return Ok(Outcome::Exited(0));
    }

    let signals = Signals::register()?;
    let mut is_complete = true;
    let mut check = |result: Result<()>| {
        if let Err(error) = result
            && signals.stop().is_none()
        {
            notice(format!("{error:#}"));
            is_complete = false;
        }
    };
    check(match fixed {
        Some(reason) => {
            notice(format!(
                "the system of the VMs is not updated, because {reason}"
            ));
            Ok(())
        }
        None => update_system(settings, &signals),
    });

    // Several profiles can use the same version.
    let mut known: Vec<(BuiltIn, Choice)> = Vec::new();
    for name in global.profiles.enabled() {
        let built_in = global.profiles.built_in(Some(name));
        let choice = global.profiles.agent(Some(name));
        let choice = choice.map_or_else(
            || Choice::Version(NEWEST.to_owned()),
            |(choice, _)| choice.clone(),
        );
        if !known.contains(&(built_in, choice.clone())) {
            known.push((built_in, choice));
        }
    }
    for (agent, choice) in known {
        if signals.stop().is_none() {
            check(update_agent(agent, &choice, settings, &signals));
        }
    }
    Ok(match signals.stop() {
        Some(signal) => Outcome::Stopped(signal),
        None => Outcome::Exited(u8::from(!is_complete)),
    })
}

fn roll_back(settings: &Settings) -> Result<()> {
    let systems = Systems::new(&settings.cache, &settings.image)?;
    let is_updated = systems.current()?.is_some();
    let system = systems.open()?.roll_back()?;
    let word = if is_updated { "now" } else { "already" };
    notice(format!(
        "new sessions {word} use {}. hotdesk no longer updates it by itself, until you run 'hotdesk update' or \
         install a hotdesk with a newer system",
        describe(system.as_ref())
    ));
    Ok(())
}

fn update_system(settings: &Settings, signals: &Signals) -> Result<()> {
    let result = settings
        .updater()
        .update(Cause::User, signals)
        .inspect_err(|error| warn!("cannot update the system of the VMs: {error:#}"));
    let updated = result.map_err(|error| error.context("cannot update the system of the VMs"))?;
    let state = Systems::new(&settings.cache, &settings.image)?.state()?;
    let missing =
        missing(&state).filter(|_| matches!(updated, Updated::Nothing | Updated::Installed(_)));
    missing.iter().for_each(notice);
    match updated {
        Updated::Nothing => notice(if missing.is_some() {
            "there are no other security updates for the system of the VMs"
        } else {
            "the system of the VMs has all security updates"
        }),
        Updated::Installed(names) if names.is_empty() => notice(
            "new sessions use another system of the VMs, because Debian's server no longer has some of the updates",
        ),
        Updated::Installed(names) => notice(format!(
            "new sessions use the updated system of the VMs. Changed packages: {}",
            names.join(", ")
        )),
        Updated::RolledBack => {
            bail!("the update was thrown away, because you have rolled back the system")
        }
        Updated::Stopped(_) => {}
    }
    Ok(())
}

fn update_agent(
    agent: BuiltIn,
    choice: &Choice,
    settings: &Settings,
    signals: &Signals,
) -> Result<()> {
    let version = match choice {
        Choice::Package(package) => {
            notice(format!(
                "{agent} is not updated, because it is the package {}",
                package.display()
            ));
            return Ok(());
        }
        Choice::Version(version) => version,
    };
    let wanted = agent::parse(agent, version)?;
    if let Wanted::Exact(version) = &wanted {
        notice(format!(
            "{agent} is not updated, because you have chosen the version {version}"
        ));
        return Ok(());
    }
    let installed = || anyhow::Ok(agent::installer(agent, settings).state(&wanted)?.installed);
    // The first session downloads it.
    let Some(before) = installed()? else {
        return Ok(());
    };
    let stopped = || signals.stop().is_some();
    agent::install(agent, &wanted, settings, &stopped)
        .map_err(|error| error.context(format!("cannot update {agent}")))?;
    let after = installed()?.unwrap_or_default();
    ensure!(
        !after.is_empty(),
        "the new version of {agent} was deleted. Please try again"
    );
    notice(if after == before {
        format!("{agent} {after} is the newest version ({wanted})")
    } else {
        format!("new sessions use {agent} {after} instead of {before}")
    });
    Ok(())
}

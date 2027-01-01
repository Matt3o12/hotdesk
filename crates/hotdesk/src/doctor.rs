//! Runs the checks of a start without starting anything, and shows all results together.
//!
//! The checks themselves belong to those who need them at the start. This only changes nothing, asks nothing, and
//! goes on after a problem.

mod attempt;
mod contents;
mod ports;
mod report;
mod running;
mod surroundings;
mod updates;

use std::{
    collections::{BTreeMap, BTreeSet},
    env, iter,
    path::Path,
};

use anyhow::{Context, Error, Result};
use hotdesk_config::{Config, Profiles, Variable};
use hotdesk_notice::size;
use hotdesk_vm::Backend;

use crate::{
    accept::Described,
    agent_state,
    cli::{Cli, Wanted},
    configuration::{Configuration, check_global},
    editor,
    project_files::ProjectFiles,
    return_memory,
    settings::Settings,
    start, storage,
};
use attempt::{Attempt, MEMORY};
use report::{Report, Status};

pub use contents::contents;

/// Checks this computer, the configuration and what it names, for sessions in the current folder. Returns whether
/// there is no problem.
pub fn everything(cli: &Cli, home: &Path) -> Result<bool> {
    let mut report = Report {
        home: home.to_str().map(ToOwned::to_owned),
        ..Report::default()
    };
    let settings = Settings::from_environment()
        .inspect_err(|error| report.problem("installation", error))
        .ok();
    let abilities = settings
        .as_ref()
        .and_then(|settings| check_computer(&settings.backend, &mut report));
    if let Some(settings) = &settings {
        surroundings::check_space(&settings.cache, &mut report);
    }
    let configurations = configurations(cli, home, &mut report);
    updates::check_hotdesk(&mut report);
    // What is the same for all profiles
    let any = configurations
        .first()
        .map(|(configuration, _)| configuration);
    if let Some((settings, configuration)) = settings.as_ref().zip(any) {
        updates::check_system(configuration.image_updates.value, settings, &mut report);
        let wanted = configuration.return_memory.value;
        if let Some((is_on, text)) = return_memory::describe(wanted, &settings.backend) {
            let status = if is_on { Status::Ok } else { Status::Info };
            report.add(status, MEMORY, text);
        }
    }
    let is_wanted = |enable: fn(&Config) -> bool| {
        let mut all = configurations.iter();
        all.any(|(configuration, _)| enable(&configuration.config))
    };
    let has_clipboard = |settings: &Settings| settings.clipboard.is_some();
    let pastes = settings.as_ref().is_some_and(has_clipboard)
        && is_wanted(|config| config.paste.enable.value);
    surroundings::check_terminal(pastes, is_wanted(has_editor), &mut report);
    check_editor(&configurations, &mut report);
    let mut wanted_ports = BTreeMap::new();
    for (configuration, _) in &configurations {
        let ports = start::ports(&configuration.config).into_iter();
        wanted_ports.extend(ports.map(|(port, name)| (port, name.to_owned())));
    }

    if let Some(Abilities { kvm, rosetta }) = &abilities {
        for (topic, ability, is_wanted) in [
            (KVM, kvm, is_wanted(|config| config.kvm.enable.value)),
            (
                ROSETTA,
                rosetta,
                is_wanted(|config| config.rosetta.enable.value),
            ),
        ] {
            if let Err(reason) = ability
                && !is_wanted
            {
                report.add(Status::Info, topic, reason);
            }
        }
    }
    match &settings {
        Some(settings) if !configurations.is_empty() => {
            check_profiles(
                cli,
                configurations,
                settings,
                abilities.as_ref(),
                &mut report,
            )?;
        }
        _ => report.add(
            Status::Info,
            "the rest",
            "folders, files and profiles can only be checked without the problems above",
        ),
    }
    if let Some(settings) = &settings {
        look_for_leftovers(settings, &mut report);
        running::check(&settings.cache, &mut report);
        ports::check(&settings.cache, &wanted_ports, &mut report);
    }
    report.finish()
}

/// Checks each profile in the current folder, and then the servers of their agents.
fn check_profiles(
    cli: &Cli,
    configurations: Vec<(Configuration, bool)>,
    settings: &Settings,
    abilities: Option<&Abilities>,
    report: &mut Report,
) -> Result<()> {
    let current = env::current_dir().context("cannot use the current folder")?;
    let place = hotdesk_folders::check_current(&current, &settings.home);
    if let Err(reason) = &place {
        let text = format!(
            "no session starts in this folder, so nothing that depends on a project was checked. Run 'hotdesk doctor' \
             in a project to do that. The reason: {reason:#}"
        );
        report.add(Status::Info, "project", text);
    }
    let mut servers = Vec::new();
    for (configuration, is_blocked) in configurations {
        let server = Attempt {
            configuration: &configuration,
            settings,
            has_project: place.is_ok(),
            is_blocked: is_blocked || abilities.is_none(),
        }
        .check(abilities, report);
        let Some(api) = server else {
            continue;
        };
        let is_suspicious =
            !cli.accept_project_files && is_server_suspicious(&configuration, &settings.home);
        let Some(profile) = configuration.profile else {
            continue;
        };
        if is_suspicious {
            let text = format!(
                "the server of the profile {} was not checked, because it is from project files that you have not \
                 accepted yet",
                profile.name
            );
            report.add(Status::Info, "network", text);
            continue;
        }
        servers.push((profile.name, configuration.built_in, api));
    }
    surroundings::check_network(&servers, report);
    Ok(())
}

fn has_editor(config: &Config) -> bool {
    editor::command(config, |name| env::var_os(name)).is_some()
}

/// Whether the variable names a command that opens the user's editor anyway
fn is_replaced(config: &Config, name: &str, value: &Variable) -> bool {
    let value = match value {
        Variable::Value(value) => Some(value.clone()),
        Variable::Forward => env::var(name).ok(),
        Variable::File(_) => None,
    };
    value.is_some_and(|value| config.editor.replace.value.contains(&value))
}

/// Mentions variables that programs in the VM use instead of the user's editor.
fn check_editor(configurations: &[(Configuration, bool)], report: &mut Report) {
    let mut found = BTreeSet::new();
    for (configuration, _) in configurations {
        let config = &configuration.config;
        let variables = config.env.active().filter(|_| has_editor(config));
        found.extend(
            variables
                .filter(|(name, _, _)| ["EDITOR", "VISUAL"].contains(name))
                .filter(|(name, value, _)| !is_replaced(config, name, value))
                .map(|(name, _, source)| format!("{name} in [env] ({source})")),
        );
    }
    for variable in found {
        let text = format!(
            "programs in the VM use the editor there because of {variable}. Without that, they open files in your own \
             editor"
        );
        report.add(Status::Info, "editor", text);
    }
}

/// Mentions what the user could clean up. If something cannot be read, this is not the place to say so.
fn look_for_leftovers(settings: &Settings, report: &mut Report) {
    let Ok((space, answers)) = storage::left_behind(settings) else {
        return;
    };
    let space = (space > 0).then(|| format!("up to {}", size(space)));
    let answers = match answers {
        0 => None,
        1 => Some("1 answer".to_owned()),
        count => Some(format!("{count} answers")),
    };
    let left: Vec<_> = space.into_iter().chain(answers).collect();
    if !left.is_empty() {
        let text = format!(
            "{} of folders that no longer exist are left. 'hotdesk storage cleanup' shows them, and asks before it \
             deletes them",
            left.join(" and ")
        );
        report.add(Status::Info, "storage", text);
    }
}

const KVM: &str = "KVM in the VM";
const ROSETTA: &str = "Rosetta";

/// What extensions need from this computer, or why it does not have it
struct Abilities {
    kvm: Result<(), String>,
    rosetta: Result<(), String>,
}

/// Returns nothing if this computer cannot run VMs at all.
fn check_computer(backend: &impl Backend, report: &mut Report) -> Option<Abilities> {
    if let Err(error) = backend.check() {
        report.problem("hypervisor", &error);
        return None;
    }
    let works = format!("{} works", hotdesk_backend::NAME);
    report.add(Status::Ok, "hypervisor", works);
    let mut check = |topic, result: Result<()>| {
        if result.is_ok() {
            report.add(Status::Ok, topic, "supported by this computer");
        }
        result.map_err(|error| format!("{error:#}"))
    };
    Some(Abilities {
        kvm: check(KVM, backend.check_nesting()),
        rosetta: check(ROSETTA, backend.check_translator()),
    })
}

/// The settings for a shell without a profile, and for all profiles that can be started. Nothing if a file has a
/// mistake, because everything else depends on it. Also says whether a variable has a mistake that stops the session.
fn configurations(cli: &Cli, home: &Path, report: &mut Report) -> Vec<(Configuration, bool)> {
    let global = check_global(home);
    match &global {
        Ok((file, _)) => report.add(Status::Ok, "global file", file),
        Err(error) => report.problem("global file", error),
    }
    let project = ProjectFiles::read(home);
    match &project {
        Ok(files) => {
            report.add(Status::Ok, PROJECT_FILES, files.describe());
            check_accepted(files, home, report);
        }
        Err(error) => report.problem(PROJECT_FILES, error),
    }
    let (Ok((_, global)), Ok(_)) = (global, project) else {
        return Vec::new();
    };
    // One that nobody uses would only be noise. New users should still see the default one.
    let is_used = |name: &str| agent_state::is_used(&global.profiles, name, home);
    let is_new = !global.profiles.enabled().any(is_used);
    let is_shown =
        |name: &&str| is_used(name) || is_new && Some(*name) == global.profiles.default_name();
    let profiles = global.profiles.enabled().filter(is_shown);
    let profiles = profiles.map(|name| Wanted::Agent(name.into()));
    check_default(&global.profiles, is_new, &is_used, report);
    let mut found = Vec::new();
    for profile in iter::once(Wanted::Nothing).chain(profiles) {
        let mut is_blocked = false;
        let mut wrong = |error: Error| {
            is_blocked = true;
            report.problem("variables", &error);
            Ok(())
        };
        match Configuration::load_profile(cli, &profile, home, &mut wrong) {
            Ok(configuration) => found.push((configuration, is_blocked)),
            Err(error) => report.problem("settings", &error),
        }
    }
    found
}

/// Says what 'hotdesk' starts without a name.
fn check_default(
    profiles: &Profiles,
    is_new: bool,
    is_used: &dyn Fn(&str) -> bool,
    report: &mut Report,
) {
    let (status, text) = match profiles.default_name() {
        None => (
            Status::Info,
            "there is none, so 'hotdesk' alone only lists the profiles".to_owned(),
        ),
        // Whoever only uses another agent could be surprised.
        Some(name) if !is_new && !is_used(name) && !profiles.has_chosen_default() => (
            Status::Info,
            format!(
                "'hotdesk' alone starts {name}, which you have not used yet. default-profile in the global file can \
                 name another one"
            ),
        ),
        Some(name) => (Status::Ok, name.to_owned()),
    };
    report.add(status, "default profile", text);
}

/// Whether the user has accepted these files. Nothing is asked here.
fn check_accepted(files: &ProjectFiles, home: &Path, report: &mut Report) {
    match Described::new(files, home) {
        Ok(Described { text: None, .. }) => {}
        Ok(Described {
            text: Some(text), ..
        }) => report.add(Status::Info, PROJECT_FILES, text),
        Err(error) => report.problem(PROJECT_FILES, &error),
    }
}

/// Whether a server is only known from files that the user has not accepted. An agent could have written them, and learn from
/// a connection that somebody is there, or reach something in the network of this computer.
fn is_server_suspicious(configuration: &Configuration, home: &Path) -> bool {
    configuration.has_server_of_project()
        && !Described::new(configuration.project(), home).is_ok_and(|found| found.is_accepted)
}

const PROJECT_FILES: &str = "project files";

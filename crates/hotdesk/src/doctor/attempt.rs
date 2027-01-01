//! Tries one session out: the checks of a start, in the same order, but nothing starts.

use std::{env, path::Path};

use anyhow::{Result, anyhow};
use hotdesk_agent_account::{Account, Api};
use hotdesk_config::{Config, EntryError, Section};
use hotdesk_dev_shell::{Choice, Found, unknown};
use hotdesk_extensions::optional;
use hotdesk_folders::{Added, AddedError, Folders};
use hotdesk_rules::MAX_APART;
use hotdesk_session::check_memory;
use hotdesk_state_files::Kept;
use hotdesk_vm::{Backend, check_devices};

use super::{Abilities, KVM, ROSETTA, Report, Status, surroundings};
use crate::{
    agent::{self, Note},
    agent_state::{self, AgentState},
    caches,
    configuration::{Configuration, GROUPS},
    dev_shell::WITHOUT,
    extensions,
    inputs::{Inputs, Planned, git},
    known_agents::{facts, with_open_sandbox},
    projects::{self, Preview},
    return_memory,
    settings::Settings,
    start,
};

pub const RESOURCES: &str = "memory and CPUs";

/// About giving it back to this computer
pub const MEMORY: &str = "memory";

/// A session that could be started here, or in a project
pub struct Attempt<'a> {
    pub configuration: &'a Configuration,
    pub settings: &'a Settings,
    /// Whether a session could start in the current folder at all. Everything else is still checked if not.
    pub has_project: bool,
    /// Something else is already known that stops it.
    pub is_blocked: bool,
}

impl Attempt<'_> {
    /// In the order of a start. Returns where the profile looks for the agent's API, if this is known.
    pub fn check(&self, abilities: Option<&Abilities>, report: &mut Report) -> Option<Api> {
        let Self {
            configuration,
            settings,
            is_blocked,
            ..
        } = self;
        let config = &configuration.config;
        let earlier = report.found;
        let profile = configuration.profile.as_ref();
        let topic = profile.map_or_else(
            || "shell".to_owned(),
            |profile| format!("profile {}", profile.name),
        );

        if let Some(Abilities { kvm, rosetta }) = abilities {
            let check = || kvm.clone().map_err(|reason| anyhow!(reason));
            let settings = &config.kvm;
            match optional::KVM.provide(settings.enable.value, settings.require.value, check) {
                Ok(kvm) => report.warnings(KVM, kvm.warning),
                Err(error) => report.problem(KVM, &error),
            }
            let settings = &config.rosetta;
            let check = || rosetta.clone().map_err(|reason| anyhow!(reason));
            match optional::ROSETTA.provide(settings.enable.value, settings.require.value, check) {
                Ok(rosetta) => report.warnings(ROSETTA, rosetta.warning),
                Err(error) => report.problem(ROSETTA, &error),
            }
        }
        self.check_resources(report);
        if profile.is_some() {
            // What a shell leaves out is no mistake.
            report.warnings(
                "variables",
                configuration.notices(&|name| env::var_os(name)),
            );
        }

        if let Err(error) = agent::check(configuration) {
            report.problem("agent", &error);
        }
        match agent::note(configuration, settings) {
            Ok(Some(Note::Hint(text))) => report.hint_once("agent", &text),
            Ok(Some(Note::Warning(text))) => report.add(Status::Warning, "agent", text),
            // An unusable version was already mentioned.
            Ok(None) | Err(_) => {}
        }

        let mut account = None;
        let mut outcome = self.refusal();
        // What does not fit to this project is no mistake then.
        let session = Attempt {
            has_project: self.has_project && outcome.is_none(),
            ..*self
        };
        if let Some((folders, added)) = session.folders(report) {
            if profile.is_none() && session.has_project {
                report.add(Status::Ok, "project", folders.project.display());
            }
            report.warnings("folders", start::mentions(&folders));
            let state = profile.and_then(|_| session.state(&folders, &topic, report));
            session.check_reach(&folders, &added, state.as_ref(), report);
            let dev_shell = session.has_dev_shell(&folders, state.as_ref());
            match &dev_shell {
                Ok(_) if !session.has_project => {}
                Ok(_) => match projects::preview(configuration, settings, &folders) {
                    Ok(Preview::Starts) => {}
                    Ok(Preview::Refused(reason) | Preview::Asks(reason)) => outcome = Some(reason),
                    Err(error) => report.problem(GROUPS, &error),
                },
                Err(error) => report.problem("dev shell", error),
            }
            if let Ok(DevShell::Unknown(reason)) = &dev_shell {
                report.add(Status::Warning, "dev shell", reason);
            }
            let dev_shell = dev_shell.unwrap_or(DevShell::Plain);
            account = session.check_inputs(&folders, state.as_ref(), &dev_shell, &topic, report);
        }

        profile?;
        if *is_blocked || report.found > earlier {
            report.add(
                Status::Info,
                &topic,
                "does not start because of problems above",
            );
        } else if let Some(reason) = outcome {
            report.add(Status::Info, &topic, reason);
        } else {
            let place = if session.has_project {
                "here"
            } else {
                "in a project"
            };
            report.add(Status::Ok, &topic, format!("can start {place}"));
        }
        let account = account?;
        surroundings::check_login(&account, &topic, report);
        Some(account.api)
    }

    /// Whether this computer has what the VM should get, and can get back what it no longer needs.
    fn check_resources(&self, report: &mut Report) {
        let (config, backend) = (&self.configuration.config, &self.settings.backend);
        let memory = config.memory.value.mib();
        let resources = check_memory(memory)
            .and_then(|()| backend.check_resources(config.cpus.value.get(), memory));
        if let Err(error) = resources {
            report.problem(RESOURCES, &error);
        }
        if let Err(error) = return_memory::is_on(&self.configuration.return_memory, backend) {
            report.problem(MEMORY, &error);
        }
    }

    /// Why the profile does not start in this project, whatever else the session gets. Nothing if this is not certain.
    fn refusal(&self) -> Option<String> {
        if !self.has_project || self.configuration.limits().is_none() {
            return None;
        }
        let folders = start::folders(self.configuration, &[], true, self.settings).ok()?;
        match projects::preview(self.configuration, self.settings, &folders) {
            Ok(Preview::Refused(reason)) => Some(reason),
            _ => None,
        }
    }

    /// The folders for the session, and those of the added ones that can be used. Nothing if the project itself is the
    /// problem.
    fn folders(&self, report: &mut Report) -> Option<(Folders, Vec<Added>)> {
        let mut added = self.configuration.added.clone();
        loop {
            let found = start::folders(self.configuration, &added, self.has_project, self.settings);
            let error = match found {
                Ok(folders) => return Some((folders, added)),
                Err(error) => error,
            };
            let wrong = error.downcast_ref::<AddedError>();
            report.problem(wrong.map_or("project", |_| "folders"), &error);
            // Go on without this folder.
            let (wrong, count) = (wrong?, added.len());
            added.retain(|folder| !wrong.is_about(folder));
            if added.len() == count {
                return None;
            }
        }
    }

    fn state(&self, folders: &Folders, topic: &str, report: &mut Report) -> Option<AgentState> {
        let configuration = self.configuration;
        let state = AgentState::find(configuration, self.settings, folders)
            .inspect_err(|error| report.problem(topic, error))
            .ok()??;
        report.warnings(topic, state.warning.clone());
        if state.kept() == Kept::WithUser && !state.folder.exists() {
            let missing = format!(
                "the folder {} for {} state does not exist. The first session creates it",
                state.folder.display(),
                facts(configuration.built_in).owner
            );
            // Everybody has these profiles, also before the first session.
            let is_expected = configuration
                .profile
                .as_ref()
                .is_some_and(|profile| !profile.is_own && profile.state.is_none());
            let status = if is_expected {
                Status::Info
            } else {
                Status::Warning
            };
            report.add(status, topic, missing);
        }
        Some(state)
    }

    /// Whether the VM could change what the next one gets.
    fn check_reach(
        &self,
        folders: &Folders,
        added: &[Added],
        state: Option<&AgentState>,
        report: &mut Report,
    ) {
        let configuration = self.configuration;
        let state = state.and_then(AgentState::writable);
        for (topic, error) in configuration.within_reach(folders, added, state) {
            report.problem(topic, &error);
        }
        if configuration.groups.folders.is_empty() {
            return;
        }
        let groups = projects::groups(&configuration.groups, self.settings).map(drop);
        if configuration.limits().is_some() {
            if let Err(error) = groups {
                report.problem(GROUPS, &error);
            }
            return;
        }
        // A session of this profile does not look at the groups.
        let folders = configuration.check_groups(folders, state);
        for error in folders.chain([groups]).filter_map(Result::err) {
            report.add(Status::Warning, GROUPS, format!("{error:#}"));
        }
    }

    fn has_dev_shell(&self, folders: &Folders, state: Option<&AgentState>) -> Result<DevShell> {
        let Self {
            configuration: Configuration { dev_shell, .. },
            settings,
            has_project,
            ..
        } = self;
        let is_elsewhere = matches!(
            dev_shell,
            Choice::None
                | Choice::Named {
                    folder: Some(_),
                    ..
                }
                | Choice::Remote { .. }
        );
        if !has_project && !is_elsewhere {
            return Ok(DevShell::Unchecked);
        }
        let state = state.and_then(AgentState::writable);
        let check = |folder: &Path| folders.usable(folder, state);
        let found = hotdesk_dev_shell::find(
            dev_shell,
            &folders.project,
            &settings.home,
            &settings.git,
            &check,
        );
        match found {
            Ok(Found::Nothing) => Ok(DevShell::Plain),
            Ok(Found::Unknown(flake)) => Ok(DevShell::Unknown(unknown(&flake))),
            Ok(Found::Flake(_)) => Ok(DevShell::Flake),
            Err(error) if *dev_shell == Choice::Project => Err(anyhow!("{error:#}. {WITHOUT}")),
            Err(error) => Err(error),
        }
    }

    /// Variables, files and caches, and everything else that the session gets. Returns what is known about the agent's
    /// account.
    fn check_inputs(
        &self,
        folders: &Folders,
        state: Option<&AgentState>,
        dev_shell: &DevShell,
        topic: &str,
        report: &mut Report,
    ) -> Option<Account> {
        let has_flake = matches!(dev_shell, DevShell::Flake);
        // The dev shell can have the programs that are missing. Nobody knows before it is prepared.
        let has_programs = has_flake || matches!(dev_shell, DevShell::Unchecked);
        let git = match git(&self.configuration.config, self.settings, folders, state) {
            Ok(git) => {
                report.warnings("Git", git.warnings);
                git.rules
            }
            Err(error) => {
                report.problem("session", &error);
                return None;
            }
        };
        let check = |config: &Config| {
            let git = git.clone();
            let builds = caches::builds_folder(self.settings, folders);
            // KVM and Rosetta only add scripts, which are never wrong.
            let rules = extensions::rules(config, Some(builds));
            let inputs = Inputs::new(config, self.settings, folders, state, git, rules)?;
            inputs.plan(&[], &[])
        };
        let mut config = self.configuration.config.clone();
        if !self.has_project {
            let caches = &mut config.caches.0;
            caches.retain(|_, cache| !cache.value.0.as_ref().is_some_and(caches::needs_project));
        }
        let planned = check_entries(&config, &check, report)?;
        let Planned {
            warnings,
            uncertain_warnings,
            plan,
            login,
            ..
        } = planned;
        // Without a project, nobody knows whether there is a dev shell.
        let programs = agent::disks(self.configuration) + usize::from(has_flake);
        if let Err(error) = check_devices(plan.devices(), plan.kept().len() + programs) {
            report.problem("folders", &error);
        }
        if let Err(error) = self.settings.backend.check_groups() {
            let text =
                format!("only {MAX_APART} other worktrees of a project can be mounted: {error:#}");
            if plan.left_out.is_empty() {
                report.hint_once("folders", &text);
            } else {
                report.add(Status::Warning, "folders", text);
            }
        }
        report.warnings(topic, warnings);
        // Without arguments of the user, which can change this
        let command = [facts(self.configuration.built_in).program.into()];
        let has_docker = self.configuration.config.docker.enable.value;
        let (_, warnings) =
            with_open_sandbox(&command, &login, &plan, &folders.current, has_docker);
        report.warnings(topic, warnings);
        if !has_programs {
            report.warnings(topic, uncertain_warnings);
        }
        // Without a profile, there is none.
        state?;
        if let Err(error) = login.check() {
            if has_programs {
                report.add(
                    Status::Warning,
                    topic,
                    agent_state::unless_dev_shell(&error),
                );
            } else {
                report.problem(topic, &error);
            }
            return None;
        }
        login.account(&plan.variables)
    }
}

/// Checks these settings. A start ends with the first mistake. If only one entry is the reason, this reports it and goes
/// on without it. Returns the result for the rest, or nothing after another mistake.
pub fn check_entries<R>(
    config: &Config,
    check: &dyn Fn(&Config) -> Result<R>,
    report: &mut Report,
) -> Option<R> {
    let mut config = config.clone();
    loop {
        let error = match check(&config) {
            Ok(result) => return Some(result),
            Err(error) => error,
        };
        let wrong = error.downcast_ref::<EntryError>();
        let topic = wrong.map_or("session", |wrong| match wrong.section {
            Section::Env => "variables",
            Section::Files => "files",
            Section::Caches => "caches",
        });
        report.problem(topic, &error);
        if !config.without(wrong?) {
            return None;
        }
    }
}

enum DevShell {
    Plain,
    /// There is one, but it is not used for this reason.
    Unknown(String),
    Flake,
    /// Only the project could tell.
    Unchecked,
}

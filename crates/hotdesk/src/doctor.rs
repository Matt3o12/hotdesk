//! Runs the checks of a start without starting anything, and shows all results together.
//!
//! The checks themselves belong to those who need them at the start. This only changes nothing, asks nothing, and
//! goes on after a problem.

mod ports;
mod surroundings;
mod updates;

use std::{
    collections::{BTreeMap, BTreeSet},
    env,
    fmt::Display,
    io::{Write, stdout},
    iter,
    path::Path,
    slice,
};

use anyhow::{Context, Error, Result, anyhow};
use hotdesk_agent_account::{Account, Api};
use hotdesk_config::{BuiltIn, Config, EntryError, Section, StateChoice, Variable};
use hotdesk_dev_shell::{Choice, Found, unknown};
use hotdesk_folders::{Added, AddedError, Folders};
use hotdesk_notice::{printable, size};
use hotdesk_projects::Groups;
use hotdesk_rules::{MAX_APART, Plan, Rule};
use hotdesk_running::Session as Running;
use hotdesk_session::{Oddity, check_memory, oddities};
use hotdesk_state_files::Kept;
use hotdesk_variables::Wanted;
use hotdesk_vm::{Backend, check_devices};

use crate::{
    accept::Described,
    agent::{self, Note},
    caches,
    cli::Cli,
    configuration::{ANY_HOME, Configuration, check_global, read_any_global},
    dev_shell::WITHOUT,
    editor,
    extensions::nix,
    files,
    inputs::{Inputs, Planned, git},
    mentions,
    project_files::ProjectFiles,
    projects::{self, Preview},
    settings::{Settings, home},
    state::{self, AgentState, CLAIMS},
    storage,
};

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Status {
    Ok,
    /// Good to know, but not a mistake
    Info,
    /// A session starts, but maybe not as the user expects.
    Warning,
    /// Stops a session.
    Problem,
}

impl Status {
    fn name(self) -> &'static str {
        match self {
            Self::Ok => "ok",
            Self::Info => "info",
            Self::Warning => "warning",
            Self::Problem => "problem",
        }
    }
}

struct Line {
    status: Status,
    /// What it is about
    topic: String,
    text: String,
}

#[derive(Default)]
struct Report {
    lines: Vec<Line>,
    /// Counts each problem as often as it was found.
    found: usize,
    /// Shown as `~`, if it is known
    home: Option<String>,
}

impl Report {
    /// Several profiles can have the same problem. It is only shown once, for the one that it is worst for.
    fn add(&mut self, status: Status, topic: &str, text: impl Display) {
        let text = text.to_string();
        self.found += usize::from(status == Status::Problem);
        let is_same = |line: &&mut Line| line.status >= Status::Warning && line.text == text;
        if status >= Status::Warning
            && let Some(line) = self.lines.iter_mut().find(is_same)
        {
            line.status = line.status.max(status);
            return;
        }
        self.lines.push(Line {
            status,
            topic: topic.to_owned(),
            text,
        });
    }

    fn problem(&mut self, topic: &str, error: &Error) {
        self.add(Status::Problem, topic, format!("{error:#}"));
    }

    fn warnings(&mut self, topic: &str, warnings: impl IntoIterator<Item = String>) {
        for warning in warnings {
            self.add(Status::Warning, topic, warning);
        }
    }

    /// For what is the same in several profiles.
    fn hint_once(&mut self, topic: &str, text: &str) {
        if !self.lines.iter().any(|line| line.text == text) {
            self.add(Status::Info, topic, text);
        }
    }

    fn count(&self, status: Status) -> usize {
        let lines = self.lines.iter();
        lines.filter(|line| line.status == status).count()
    }

    fn show(&self) -> String {
        let topic = |line: &Line| printable(&line.topic);
        let widths = self.lines.iter().map(|line| topic(line).chars().count());
        let width = widths.max().unwrap_or_default();
        let mut shown = String::new();
        for line in &self.lines {
            // The text can have several lines, for example with a part of a file. None of them may look like another
            // result.
            let mut start = format!("{:7}  {:width$}", line.status.name(), topic(line));
            for text in line.text.lines() {
                let text = format!("{start}  {}", printable(&self.shorten(text)));
                shown.push_str(text.trim_end());
                shown.push('\n');
                start = " ".repeat(9 + width);
            }
        }
        let count = |status, name| match self.count(status) {
            0 => format!("no {name}s"),
            1 => format!("1 {name}"),
            count => format!("{count} {name}s"),
        };
        let problems = count(Status::Problem, "problem");
        let warnings = count(Status::Warning, "warning");
        format!("{shown}\n{problems}, {warnings}\n")
    }

    /// Writes `~` for the home folder at the start of each path.
    fn shorten(&self, text: &str) -> String {
        let Some(home) = &self.home else {
            return text.to_owned();
        };
        let mut shown = String::new();
        for (number, part) in text.split(&format!("{home}/")).enumerate() {
            if number > 0 {
                // It can also be in the middle of a longer path.
                let is_start = shown.is_empty() || shown.ends_with([' ', '\'', '"', '(']);
                shown.push_str(if is_start { "~" } else { home });
                shown.push('/');
            }
            shown.push_str(part);
        }
        shown
    }

    /// Prints everything. Returns whether there is no problem.
    fn finish(&self) -> Result<bool> {
        stdout().write_all(self.show().as_bytes())?;
        Ok(self.count(Status::Problem) == 0)
    }
}

/// Checks this computer, the configuration and what it names, for sessions in the current folder. Returns whether
/// there is no problem.
pub fn everything(cli: &Cli) -> Result<bool> {
    let home = home()?;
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
    let configurations = configurations(cli, &home, &mut report);
    updates::check_hotdesk(&mut report);
    // They are the same for all profiles.
    let updates = configurations.first();
    let updates = updates.map(|(configuration, _)| configuration.image_updates.value);
    if let Some((settings, is_on)) = settings.as_ref().zip(updates) {
        updates::check_system(is_on, settings, &mut report);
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
        let ports = crate::ports(&configuration.config).into_iter();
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
            let current = env::current_dir().context("cannot use the current folder")?;
            let place = hotdesk_folders::check_current(&current, &settings.home);
            if let Err(reason) = &place {
                let text = format!(
                    "no session starts in this folder, so nothing that depends on a project was checked. Run \
                     'hotdesk doctor' in a project to do that. The reason: {reason:#}"
                );
                report.add(Status::Info, "project", text);
            }
            let mut servers = Vec::new();
            for (configuration, is_blocked) in configurations {
                let server = Session {
                    configuration: &configuration,
                    settings,
                    has_project: place.is_ok(),
                    is_blocked: is_blocked || abilities.is_none(),
                }
                .check(abilities.as_ref(), &mut report);
                if server.is_some()
                    && !cli.accept_project_files
                    && is_server_suspicious(&configuration, &home)
                {
                    let profile = configuration.profile.as_deref().unwrap_or_default();
                    let text = format!(
                        "the server of the profile {profile} was not checked, because it is from project files that you \
                         have not accepted yet"
                    );
                    report.add(Status::Info, "network", text);
                    continue;
                }
                let profile = configuration.profile.zip(server);
                servers.extend(profile.map(|(name, api)| (name, configuration.built_in, api)));
            }
            surroundings::check_network(&servers, &mut report);
        }
        _ => report.add(
            Status::Info,
            "the rest",
            "folders, files and profiles can only be checked without the problems above",
        ),
    }
    if let Some(settings) = &settings {
        look_for_leftovers(settings, &mut report);
        look_at_sessions(&settings.cache, &mut report);
        ports::check(&settings.cache, &wanted_ports, &mut report);
    }
    report.finish()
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

/// Mentions what the list of the sessions does not show.
fn look_at_sessions(cache: &Path, report: &mut Report) {
    let name = |session: Option<Running>| match session {
        // Line breaks would look like the text of doctor itself.
        Some(Running { name, project, .. }) => {
            printable(&format!("the session '{name}' in {project}"))
        }
        None => "a session".to_owned(),
    };
    for oddity in oddities(cache) {
        let (status, text) = match oddity {
            Oddity::OnlyVm(session) => (
                Status::Warning,
                format!(
                    "the hotdesk of {} was killed or has crashed, but its VM still runs and uses memory. The next start \
                     of any session ends it",
                    name(session)
                ),
            ),
            Oddity::Stuck(session, pid, folder) => (
                Status::Warning,
                format!(
                    "the VM of {} was killed, but the system cannot end its process {pid}, which can still use memory. \
                     Once it is gone, the next start of any session deletes its files. If it stays, only a restart of \
                     the computer helps. If {pid} is another program by now, which can happen after a restart, you can \
                     delete {} yourself",
                    name(session),
                    printable(&folder.display().to_string())
                ),
            ),
            Oddity::InUse(session, folder) => (
                Status::Warning,
                format!(
                    "the VM of {} has ended, but the system still uses its disks in {}, and it can still use memory. Once \
                     the disks are free, the next start of any session deletes the folder. If it stays like this, only a \
                     restart of the computer helps",
                    name(session),
                    printable(&folder.display().to_string())
                ),
            ),
            Oddity::OnlyFiles(session) => (
                Status::Info,
                format!(
                    "the hotdesk of {} was killed or has crashed, and left files behind. The next start of any session \
                     deletes them",
                    name(session)
                ),
            ),
            Oddity::Unknown => (
                Status::Info,
                "a session runs that 'hotdesk list' cannot show, probably of another version of hotdesk".to_owned(),
            ),
            Oddity::Unreadable(reason) => (
                Status::Warning,
                format!("{reason}. Sessions there are not shown, and nothing cleans up after them"),
            ),
        };
        report.add(status, "sessions", text);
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
    let is_used = |name: &str| state::is_used(&global.profiles, name, home);
    let is_new = !global.profiles.enabled().any(is_used);
    let is_shown = |name: &&str| is_used(name) || is_new && *name == BuiltIn::default().name();
    let profiles = global.profiles.enabled().filter(is_shown);
    let profiles = profiles.map(|name| Some((name, true)));
    let mut found = Vec::new();
    for profile in iter::once(None).chain(profiles) {
        let mut is_blocked = false;
        let mut wrong = |error: Error| {
            is_blocked = true;
            report.problem("variables", &error);
            Ok(())
        };
        match Configuration::load_profile(cli, profile, home, &mut wrong) {
            Ok(configuration) => found.push((configuration, is_blocked)),
            Err(error) => report.problem("settings", &error),
        }
    }
    found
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
const RESOURCES: &str = "memory and CPUs";
const GROUPS: &str = "project groups";

/// A session that could be started here, or in a project
struct Session<'a> {
    configuration: &'a Configuration,
    settings: &'a Settings,
    /// Whether a session could start in the current folder at all. Everything else is still checked if not.
    has_project: bool,
    /// Something else is already known that stops it.
    is_blocked: bool,
}

impl Session<'_> {
    /// In the order of a start. Returns where the profile looks for the agent's API, if this is known.
    fn check(&self, abilities: Option<&Abilities>, report: &mut Report) -> Option<Api> {
        let Self {
            configuration,
            settings,
            is_blocked,
            ..
        } = self;
        let config = &configuration.config;
        let earlier = report.found;
        let profile = configuration.profile.as_ref();
        let topic = profile.map_or_else(|| "shell".to_owned(), |name| format!("profile {name}"));

        if let Some(Abilities { kvm, rosetta }) = abilities {
            let check = || kvm.clone().map_err(|reason| anyhow!(reason));
            match hotdesk_kvm::kvm(config.kvm.enable.value, config.kvm.require.value, check) {
                Ok(kvm) => report.warnings(KVM, kvm.warning),
                Err(error) => report.problem(KVM, &error),
            }
            let settings = &config.rosetta;
            let check = || rosetta.clone().map_err(|reason| anyhow!(reason));
            match hotdesk_rosetta::rosetta(settings.enable.value, settings.require.value, check) {
                Ok(rosetta) => report.warnings(ROSETTA, rosetta.warning),
                Err(error) => report.problem(ROSETTA, &error),
            }
        }
        let memory = config.memory.value.mib();
        let resources = check_memory(memory).and_then(|()| {
            let backend = &settings.backend;
            backend.check_resources(config.cpus.value.get(), memory)
        });
        if let Err(error) = resources {
            report.problem(RESOURCES, &error);
        }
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
        let session = Session {
            has_project: self.has_project && outcome.is_none(),
            ..*self
        };
        if let Some((folders, added)) = session.folders(report) {
            if profile.is_none() && session.has_project {
                report.add(Status::Ok, "project", folders.project.display());
            }
            report.warnings("folders", mentions(&folders));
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

    /// Why the profile does not start in this project, whatever else the session gets. Nothing if this is not certain.
    fn refusal(&self) -> Option<String> {
        if !self.has_project || self.configuration.limits.is_none() {
            return None;
        }
        let folders = crate::folders(self.configuration, &[], true, self.settings).ok()?;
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
            let found = crate::folders(self.configuration, &added, self.has_project, self.settings);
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
                state::owner(configuration.built_in)
            );
            // Everybody has these profiles, also before the first session.
            let is_expected = !configuration.is_own_profile && configuration.state.is_none();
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
        for folder in added {
            if let Err(error) = folders.check_added(slice::from_ref(folder), state) {
                report.problem("folders", &error);
            }
        }
        if let Err(error) = configuration.check_global(folders, state) {
            report.problem("configuration", &error);
        }
        for error in configuration
            .allowed(folders, state)
            .filter_map(Result::err)
        {
            report.problem("pasting", &error);
        }
        // A session only looks at the groups if its profile is limited.
        let status = if configuration.limits.is_some() {
            Status::Problem
        } else {
            Status::Warning
        };
        if !configuration.groups.folders.is_empty() {
            let groups = projects::groups(&configuration.groups, self.settings).map(drop);
            let folders = configuration.check_groups(folders, state);
            for error in folders.chain([groups]).filter_map(Result::err) {
                report.add(status, GROUPS, format!("{error:#}"));
            }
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
            // The other extensions make no difference here.
            let docker = hotdesk_docker::rules(config.docker.enable.value);
            let builds = caches::builds_folder(self.settings, folders);
            let rules = [docker, nix(config, Some(builds))].concat();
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
        let command = [agent::program(self.configuration.built_in).into()];
        let has_docker = self.configuration.config.docker.enable.value;
        let (_, warnings) =
            agent::with_open_sandbox(&command, &login, &plan, &folders.current, has_docker);
        report.warnings(topic, warnings);
        if !has_programs {
            report.warnings(topic, uncertain_warnings);
        }
        // Without a profile, there is none.
        state?;
        if let Err(error) = login.check() {
            if has_programs {
                report.add(Status::Warning, topic, state::unless_dev_shell(&error));
            } else {
                report.problem(topic, &error);
            }
            return None;
        }
        login.account(&plan.variables)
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

/// Checks these settings. A start ends with the first mistake. If only one entry is the reason, this reports it and goes
/// on without it. Returns the result for the rest, or nothing after another mistake.
fn check_entries<R>(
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

/// Checks only what is in this file, as a global one. Neither this computer nor the environment has an influence, so
/// that it can also be checked for another computer. Returns whether there is no problem.
pub fn contents(cli: &Cli, file: &Path) -> Result<bool> {
    let mut report = Report::default();
    check_contents(cli, file, &mut report);
    if report.lines.is_empty() {
        report.add(Status::Ok, FILE, file.display());
    }
    report.finish()
}

const FILE: &str = "file";

fn check_contents(cli: &Cli, file: &Path, report: &mut Report) {
    let global = match read_any_global(file) {
        Ok(global) => global,
        Err(error) => return report.problem(FILE, &error),
    };
    let mut has_limits = false;
    for profile in iter::once(None).chain(global.profiles.enabled().map(Some)) {
        match Configuration::from_global(cli, profile, file) {
            Ok(configuration) => {
                has_limits |= configuration.limits.is_some();
                if let Err(error) = agent::check_text(&configuration) {
                    report.problem("agent", &error);
                }
                check_folders(&configuration, report);
                if let Err(error) = check_memory(configuration.config.memory.value.mib()) {
                    report.problem(RESOURCES, &error);
                }
                let places = match profile {
                    // Without a folder for the state, that of the host can decide about it.
                    Some(_) => state::places(
                        configuration.built_in,
                        configuration.is_own_profile && configuration.state.is_none(),
                    ),
                    None => Vec::new(),
                };
                let disks = agent::disks(&configuration);
                let check = |config: &Config| check_config(config, &places, disks);
                check_entries(&configuration.config, &check, report);
            }
            Err(error) => report.problem(FILE, &error),
        }
    }
    let groups = Groups::new(&global.groups, BTreeMap::new(), Path::to_path_buf)
        .with_context(|| format!("cannot use the configuration in {}", file.display()));
    if let Err(error) = groups {
        let status = if has_limits {
            Status::Problem
        } else {
            Status::Warning
        };
        report.add(status, GROUPS, format!("{error:#}"));
    }
}

/// Finds folders that no computer can share with a VM.
fn check_folders(configuration: &Configuration, report: &mut Report) {
    let check = |folder: &Path| hotdesk_folders::check_anywhere(folder, Path::new(ANY_HOME));
    for (name, mount, source) in configuration.config.mounts.active() {
        let result = check(&mount.path);
        if let Err(error) =
            result.with_context(|| format!("cannot use the mount '{name}' in {source}"))
        {
            report.problem("folders", &error);
        }
    }
    let state = configuration.state.as_ref();
    if let (Some(profile), Some(state)) =
        (&configuration.profile, state.and_then(StateChoice::folder))
        && let Err(error) = check(state).with_context(|| {
            let owner = state::owner(configuration.built_in);
            format!("cannot use the folder with {owner} state")
        })
    {
        report.problem(&format!("profile {profile}"), &error);
    }
}

/// What can be said about these settings without knowing the computer. `places` is what the agent needs, and `disks` are
/// its own.
fn check_config(config: &Config, places: &[Rule], disks: usize) -> Result<()> {
    let variables = Wanted::new(&config.env, CLAIMS)?;
    let variables = variables.find(iter::empty(), &|_, _| Ok(Vec::new()))?;
    let rules = [
        variables.combine(Vec::new()).rules,
        files::places(config, Path::new(ANY_HOME), places.to_vec())?,
        caches::places(config)?,
        hotdesk_docker::rules(config.docker.enable.value),
        nix(config, None),
    ];
    let plan = Plan::new(rules.concat())?;
    // Every session sees at least the project and what Nix has built.
    check_devices(2, plan.kept().len() + disks)?;
    hotdesk_ssh::check_variables(&plan.variables)
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::Parser;
    use std::fs;

    fn found(content: &str) -> Vec<(&'static str, String)> {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("config.toml");
        fs::write(&file, content).unwrap();
        let mut report = Report::default();
        check_contents(&Cli::parse_from(["hotdesk", "doctor"]), &file, &mut report);
        let lines = report.lines.into_iter();
        lines.map(|line| (line.status.name(), line.text)).collect()
    }

    #[test]
    fn a_file_is_fine_whatever_this_computer_has() {
        for content in [
            "",
            "dev-shell = \"~/missing#a\"\n[mounts]\na = \"/missing\"\n[env]\nA = { file = \"~/missing\" }\n\
             B = { forward = true }\n[files]\na = \"~/missing\"\nb = \"missing\"\nc = \"/root/.missing\"\n\
             [paste]\nallow = [\"/\", \"~/missing\"]\n[dialogs]\ndelay = 3\n\
             [caches]\na = \"target\"\nb = \"~/.b\"\nc = \"/somewhere/target\"\n\
             d = { path = \"d\", key = \":worktree\" }\ne = { path = \"e\", key = \"work\" }",
            "cpus = 100000\nmemory = \"9999G\"\n[kvm]\nenable = true",
            "[profiles.claude]\npackage = \"/nix/store/00000000000000000000000000000000-missing\"",
            "[project-groups]\na = [\"~/a\", \"/missing\"]\n[profiles.work]\ninherits = \"claude\"\n\
             state = \"/missing\"\nallowed-in = [\"a\"]",
        ] {
            assert_eq!(found(content), [], "{content}");
        }
    }

    #[test]
    fn all_mistakes_in_a_file_are_found_once() {
        let found = found(
            "[env]\nPATH = \"/bin\"\nHOME = \"/\"\nGOOD = \"1\"\n[files]\na = \"/etc/passwd\"\n\
             [files.b]\nsource = \"~/b\"\ntarget = \"b\"\n[caches]\na = \"../a\"\n\
             \"b c\" = \"/somewhere/target\"\n[profiles.work]\ninherits = \"claude\"\ndev-shell = \"nixpkgs#a\"\n\
             [profiles.other]\ninherits = \"claude\"\n[profiles.other.env]\nPATH = \"/bin\"",
        );
        let expected = [
            "'HOME'",
            "'PATH'",
            "the file 'a'",
            "the file 'b'",
            "the cache 'a'",
            "'b c' cannot be the name",
            "profile 'other' cannot be changed",
            "profile 'work' is not usable",
        ];
        assert_eq!(found.len(), expected.len(), "{found:#?}");
        for (line, text) in found.iter().zip(expected) {
            assert!(line.0 == "problem" && line.1.contains(text), "{line:?}");
        }
    }

    #[test]
    fn entries_can_be_wrong_only_together() {
        for content in [
            "[files]\na = { source = \"/a\", target = \"~/a\" }\nb = { source = \"/b\", target = \"~/a/b\" }",
            "[caches]\na = \"a\"\nb = \"a/b\"",
            "[files]\na = \"~/a/b\"\n[caches]\na = \"~/a\"",
        ] {
            let found = found(content);
            assert_eq!(found.len(), 1, "{found:?}");
        }
    }

    #[test]
    fn a_cache_in_the_way_of_an_extension_says_what_to_do() {
        let cargo = |caches: &str| found(&format!("[cargo]\nenable = true\n[caches]\n{caches}"));
        for (own, name) in [
            ("a = \"target\"", "cargo-target"),
            ("a = \"target/debug\"", "cargo-target"),
            // It is in the way of two.
            ("a = \"~/.cargo\"\ncargo-git = false", "cargo-registry"),
        ] {
            let found = cargo(own);
            assert_eq!(found.len(), 1, "{found:?}");
            for part in ["remove 'a' in /", &format!("'{name} = false'"), "[cargo]"] {
                assert!(found[0].1.contains(part), "{part}: {found:?}");
            }
            assert_eq!(cargo(&format!("{own}\n{name} = false")), []);
        }
        assert_eq!(
            cargo("cargo-target = \"backend/target\"\na = \"target\""),
            []
        );
        let found = cargo("[files]\na = \"~/.cargo/registry/a\"");
        assert!(found[0].1.contains("'cargo-registry = false'"), "{found:?}");
    }

    #[test]
    fn some_things_are_wrong_on_every_computer() {
        let content = |line: &str| {
            format!(
                "{line}\n[profiles.work]\ninherits = \"claude\"\n[profiles.other]\ninherits = \"claude\"\n"
            )
        };
        for line in [
            "memory = \"64M\"",
            "[mounts]\na = \"~\"",
            "[mounts]\na = \"/\"",
            "[mounts]\na = { path = \"/etc\", read-only = true }",
            "[mounts]\na = \"/home\"",
            "[files]\na = \"~/.claude\"",
            "[files]\na = \"~/.claude/settings.json\"",
            "[files]\na = \"~/.claude.json\"",
            "[caches]\na = \"~/.claude/b\"",
            "[files]\na = \"~/.gemini\"",
            "[files]\na = \"~/.gemini/config/a\"",
            "[files]\na = \"~/.hotdesk/.gemini/a\"",
            "[caches]\na = \"~/.gemini/b\"",
            "[caches]\na = \"/x/../y\"",
            "[caches]\na = \"/x/.git\"",
            "[caches]\na = { path = \"a\", key = \":all\" }",
            "[profiles.claude]\npackage = \"/usr\"",
        ] {
            let found = found(&content(line));
            assert!(
                found.len() == 1 && found[0].0 == "problem",
                "{line}: {found:?}"
            );
        }
        for line in [
            "[mounts]\na = \"~/.config/a\"\n[profiles.a]\ninherits = \"claude\"\nstate = \"~/.claude\"",
            "[profiles.a]\ninherits = \"claude\"\nstate = \"~/.local/state/claude/a\"",
            // Could be links to other places
            "[mounts]\na = \"/etc/a\"\nb = \"/tmp\"\nc = \"/home/agent/a\"",
            // Fine in a shell without a profile, and for a profile with its state somewhere else
            "[profiles.a]\ninherits = \"claude\"\nstate = \"~/a\"\nfiles.a = \"~/.claude.json\"",
            "[caches]\na = \"~/.claude-other\"",
        ] {
            assert_eq!(found(line), [], "{line}");
        }
        for state in ["~", "/", "/etc"] {
            let found = found(&format!(
                "[profiles.a]\ninherits = \"claude\"\nstate = \"{state}\""
            ));
            assert!(
                found.len() == 1 && found[0].1.contains("Claude's state"),
                "{found:?}"
            );
        }
    }

    #[test]
    fn too_many_entries_are_one_mistake() {
        let variables: Vec<_> = (0..1010)
            .map(|number| format!("V{number} = \"x\""))
            .collect();
        let variables = variables.join(
            "
",
        );
        let found = found(&format!("[env]\n{variables}\n[files]\na = \"/etc/a\"\n"));
        assert_eq!(found.len(), 2, "{found:?}");
        assert!(found[0].1.contains("the file 'a'") && found[1].1.contains("1010 environment"));
    }

    #[test]
    fn there_can_be_too_many_keys() {
        let content = |count: usize| {
            let caches = (0..count).map(|number| {
                format!("c{number} = {{ path = \"c{number}\", key = \"key{number}\" }}\n")
            });
            format!("[caches]\n{}", caches.collect::<String>())
        };
        assert_eq!(found(&content(19)), []);
        let found = found(&content(20));
        assert!(
            found.len() == 1 && found[0].1.contains("at most 22"),
            "{found:?}"
        );
        // Without an agent, there is one more disk.
        let without = "\n[profiles.claude]\nenable = false\n[profiles.antigravity]\nenable = false";
        assert_eq!(self::found(&(content(20) + without)), []);
    }

    #[test]
    fn only_the_text_counts() {
        let folder = tempfile::tempdir().unwrap();
        let place = |name| folder.path().join(name).display().to_string();
        fs::write(place("file"), "").unwrap();
        std::os::unix::fs::symlink("/etc", place("link")).unwrap();
        for name in ["file", "link"] {
            let place = place(name);
            let content = format!(
                "[mounts]\na = \"{place}\"\n[caches]\na = \"{place}\"\nb = \"{place}-b/c\"\n[files]\n\
                 a = {{ source = \"{place}\", target = \"~/a\" }}\n[env]\nA = {{ file = \"{place}\" }}\n\
                 [project-groups]\na = [\"{place}\"]\n[profiles.a]\ninherits = \"claude\"\n\
                 state = \"{place}\"\nallowed-in = [\"a\"]\ndev-shell = \"{place}#a\""
            );
            assert_eq!(found(&content), [], "{content}");
        }
    }

    #[test]
    fn a_mistake_has_its_line() {
        for (content, text) in [
            ("[env]\nA = 1", "line 2"),
            (
                "[profiles.a]\ninherits = \"b\"",
                "'b', which does not exist",
            ),
            (
                "[profiles.doctor]\ninherits = \"claude\"",
                "that is a command",
            ),
        ] {
            let found = found(content);
            assert!(found[0].1.contains(text), "{found:?}");
        }
    }

    #[test]
    fn groups_only_matter_with_limits() {
        let groups = "[project-groups]\na = [\"~/a\"]\nb = [\"~/a\"]\n";
        assert_eq!(found(groups)[0].0, "warning");
        let limited = "[profiles.work]\ninherits = \"claude\"\nallowed-in = [\"a\"]";
        assert_eq!(found(&format!("{groups}{limited}"))[0].0, "problem");
    }

    #[test]
    fn the_home_folder_is_short() {
        let report = Report {
            home: Some("/home/me".to_owned()),
            ..Report::default()
        };
        assert_eq!(
            report.shorten("/home/me/a in '/home/me/b' and /mnt/home/me/c, /home/me2/d"),
            "~/a in '~/b' and /mnt/home/me/c, /home/me2/d"
        );
        assert_eq!(Report::default().shorten("/a"), "/a");
    }

    #[test]
    fn nothing_can_look_like_another_result() {
        let mut report = Report::default();
        report.add(Status::Ok, "a", "fine");
        report.problem("b\x1b", &anyhow!("first\nok  \x1b[2J"));
        report.problem("c", &anyhow!("first\nok  \x1b[2J"));
        report.warnings("c", ["one".to_owned(), "two".to_owned()]);
        assert_eq!(
            report.show(),
            "ok       a        fine\n\
             problem  b\\u{1b}  first\n                  ok  \\u{1b}[2J\n\
             warning  c        one\n\
             warning  c        two\n\n1 problem, 2 warnings\n"
        );
        assert_eq!(report.found, 2);
    }
}

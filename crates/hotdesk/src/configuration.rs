//! Collects the settings of all sources. From here on, nobody has to know where they come from.

use std::{
    collections::BTreeMap,
    env,
    ffi::OsString,
    fmt::{Display, Write},
    fs,
    io::ErrorKind,
    path::{Path, PathBuf},
    slice,
    str::FromStr,
};

use anyhow::{Context, Error, Result, anyhow, bail, ensure};
use hotdesk_access::{Change, Session};
use hotdesk_config::{
    Agent, BuiltIn, Chosen, Config, Entries, Global, Instructions, Layer, Limits, Profiles,
    Setting, Source, State, StateChoice, Switch, Variable, Written, resolve,
};
use hotdesk_dev_shell::Choice;
use hotdesk_folders::{Added, Folders, real};
use hotdesk_notice::printable;
use hotdesk_variables::Wanted;

use crate::{
    cli::{COMMANDS, Cli, is_command},
    inputs::from_host,
    project_files::ProjectFiles,
    settings::named,
    state::{CLAIMS, Located, decides, facts, is_used, overlaps},
};

const GLOBAL: &str = "HOTDESK_CONFIG";

/// Stands for the home folder of somebody who is not known. Paths look as the user has written them.
pub const ANY_HOME: &str = "~";

const MEMORY: &str = "HOTDESK_MEMORY";
const CPUS: &str = "HOTDESK_CPUS";
const DEV_SHELL: &str = "HOTDESK_DEV_SHELL";

const ADD_DIR: &str = "--add-dir";

/// The topic of a mistake in them
pub const GROUPS: &str = "project groups";

pub struct Configuration {
    pub config: Config,
    /// The same as in `config`, but a relative folder starts at the right place.
    pub dev_shell: Choice,
    /// All folders besides the project: those from options, and the mounts of `config` that have not become
    /// one of them.
    pub added: Vec<Added>,
    /// The profile that counts. Nothing for a shell without one
    pub profile: Option<Profile>,
    /// The agent of the profile, or the default one for a shell without a profile
    pub built_in: BuiltIn,
    /// Variables of agents that this session does not get, although the files set them: those of the other agents, and
    /// without a profile those of all. Each with its source
    pub left_out: Vec<(String, Source)>,
    /// Whether the user has a profile for another agent than this one, and uses it
    uses_others: bool,
    /// Which version of the agent the session gets, and where that is written. Nothing if it starts without one, see
    /// [`Profiles::agent`]
    pub agent: Option<(Agent, Source)>,
    /// The same for all profiles that say something about it
    pub agents: Vec<(BuiltIn, Agent, Source)>,
    /// The folders with the state of all profiles, see [`Profiles::states`]
    pub states: Vec<State>,
    pub groups: GroupFolders,
    /// Whether hotdesk updates the system for VMs
    pub image_updates: Setting<bool>,
    /// What the global file and the profile say, without the project
    general: Config,
    /// The same for the profiles of the built-in agents, apart from the one that counts
    others: Vec<Other>,
    files: Files,
}

/// What only a session with a profile has
pub struct Profile {
    pub name: String,
    /// Whether the user has defined it. It then gets no variables of the agent from the host, unless the configuration
    /// names them.
    pub is_own: bool,
    /// Where the agent's state is, if the profile says something about it
    pub state: Option<StateChoice>,
    /// The same for the global instructions
    pub instructions: Option<Instructions>,
    /// Where it starts. Nothing if it starts everywhere
    pub limits: Option<Limits>,
}

impl Profile {
    /// The folder of the host with the agent's state, if the profile names one
    pub fn folder(&self) -> Option<&Path> {
        self.state.as_ref().and_then(StateChoice::folder)
    }
}

/// A built-in profile that is not the one that counts
struct Other {
    agent: BuiltIn,
    general: Config,
    /// What is wrong with it, if it cannot start
    mistake: Option<Error>,
}

/// The project groups in the global file. There are none without that file.
#[derive(Default)]
pub struct GroupFolders {
    pub file: PathBuf,
    /// As the user has written them
    pub folders: BTreeMap<String, Vec<PathBuf>>,
}

impl GroupFolders {
    /// Only needs the global file.
    pub fn load(home: &Path) -> Result<Self> {
        Ok(Self {
            file: find_global(home)?.0,
            folders: read_global(home)?.groups,
        })
    }

    pub fn names(&self) -> Vec<&str> {
        self.folders.keys().map(String::as_str).collect()
    }
}

/// The files with settings.
struct Files {
    global: PathBuf,
    /// Where relative paths in the global file start
    folder: PathBuf,
    /// The usual one can be missing.
    has_global: bool,
    project: ProjectFiles,
}

impl Configuration {
    pub fn load(cli: &Cli, home: &Path) -> Result<Self> {
        let profile = cli.profile();
        let profile = profile
            .as_ref()
            .map(|(name, is_agent)| (&**name, *is_agent));
        Self::load_profile(cli, profile, home, &mut Err)
    }

    /// The same for any profile, given by its name and whether an agent was started by it. `wrong` decides whether a
    /// variable that is not usable is an error or counts as missing.
    pub fn load_profile(
        cli: &Cli,
        profile: Option<(&str, bool)>,
        home: &Path,
        wrong: &mut dyn FnMut(Error) -> Result<()>,
    ) -> Result<Self> {
        let mut configuration = Self::from_files(cli, profile, Files::find(home)?, home)?;
        let current = env::current_dir().context("cannot use the current folder")?;
        for name in [MEMORY, CPUS, DEV_SHELL] {
            configuration
                .add_variable(name, cli, &|name| env::var_os(name), &current, home)
                .or_else(&mut *wrong)?;
        }
        configuration.add_options(cli, &current, home);
        configuration.add_mounts();
        Ok(configuration)
    }

    /// Only what this file says as a global one, independent of this computer: relative paths and `~` stay as they
    /// are at the usual place.
    pub fn from_global(cli: &Cli, profile: Option<&str>, file: &Path) -> Result<Self> {
        let files = Files {
            global: file.to_owned(),
            folder: hotdesk_places::default_configuration(Path::new(ANY_HOME)),
            has_global: true,
            project: ProjectFiles::default(),
        };
        let profile = profile.map(|name| (name, false));
        Self::from_files(cli, profile, files, Path::new(ANY_HOME))
    }

    fn from_files(
        cli: &Cli,
        profile: Option<(&str, bool)>,
        files: Files,
        home: &Path,
    ) -> Result<Self> {
        let mut configuration = Self {
            config: Config::default(),
            dev_shell: Choice::default(),
            added: cli.added(),
            profile: None,
            built_in: BuiltIn::default(),
            left_out: Vec::new(),
            uses_others: false,
            agent: None,
            agents: Vec::new(),
            states: Vec::new(),
            groups: GroupFolders::default(),
            image_updates: Setting {
                value: true,
                source: Source::Default,
            },
            general: Config::default(),
            others: Vec::new(),
            files,
        };
        // From general to specific
        let profiles = configuration.add_global(home)?;
        configuration.states = profiles.states().collect();
        let name = profile.map(|(name, _)| name);
        configuration.others = configuration.of_others(&profiles, name, home);
        let file = &configuration.files.global;
        let source = |name: &str| Source::Profile {
            name: name.to_owned(),
            file: file.clone(),
        };
        let agent = profiles.agent(profile.map(|(name, _)| name));
        configuration.agent =
            agent.map(|(agent, name)| (agent, name.map_or(Source::Default, source)));
        let agents = profiles.agents();
        configuration.agents = agents
            .map(|(built_in, agent, name)| (built_in, agent.clone(), source(name)))
            .collect();
        if let Some((name, is_agent)) = profile {
            let chosen = profiles.choose(name).map_err(|error| {
                if is_agent {
                    anyhow!("{error}. Commands are: {}", COMMANDS.join(", "))
                } else {
                    error
                }
            })?;
            configuration.add_profile(name, chosen, home)?;
        }
        configuration.general = configuration.config.clone();
        // Its paths are complete.
        let folder = configuration.files.project.folder.clone();
        for (source, layer) in configuration.files.project.layers()? {
            let shell = shell_of(&layer, &folder, &source, home)?;
            let start = match &source {
                Source::File(file) => file.parent(),
                _ => None,
            };
            let shell = shell.map(|shell| shell.or_name(start.unwrap_or(&folder)));
            configuration.add(layer, shell, &source);
        }
        let own = configuration.built_in;
        configuration.uses_others = profiles
            .enabled()
            .any(|name| profiles.built_in(Some(name)) != own && is_used(&profiles, name, home));
        let own = configuration.profile.as_ref().map(|_| own);
        configuration.left_out = leave_out_agents(&mut configuration.config.env, own);
        // Variables and options cannot change anything about toolchains.
        hotdesk_toolchains::add_caches(&mut configuration.config)?;
        Ok(configuration)
    }

    /// Adds what the global file says for all sessions.
    fn add_global(&mut self, home: &Path) -> Result<Profiles> {
        if !self.files.has_global {
            return Ok(Profiles::default());
        }
        let Files {
            global: path,
            folder,
            ..
        } = &self.files;
        let (path, folder) = (path.clone(), folder.clone());
        let Global {
            layer,
            profiles,
            groups,
            image_updates,
        } = check_names(Global::read(&path, &folder, home)?, &path)?;
        self.add_layer(layer, &folder, &Source::File(path.clone()), home)?;
        if let Some(value) = image_updates {
            self.image_updates = Setting {
                value,
                source: Source::File(path.clone()),
            };
        }
        self.groups = GroupFolders {
            file: path,
            folders: groups,
        };
        Ok(profiles)
    }

    /// What sessions with the other built-in profiles get. Only right as long as no profile was added.
    fn of_others(&self, profiles: &Profiles, own: Option<&str>, home: &Path) -> Vec<Other> {
        let others = BuiltIn::ALL.into_iter();
        let others = others.filter(|agent| own != Some(agent.name()));
        let general = others.map(|agent| {
            let (mut general, mut mistake) = (self.config.clone(), None);
            let layers = match profiles.choose(agent.name()) {
                Ok(chosen) => chosen.layers,
                Err(error) => {
                    // It can be disabled. Another profile can still have the same agent.
                    mistake = profiles
                        .enabled()
                        .any(|name| name == agent.name())
                        .then_some(error);
                    Vec::new()
                }
            };
            for (name, mut layer) in layers {
                let file = self.files.global.clone();
                let source = Source::Profile { name, file };
                let shell = shell_of(&layer, &self.files.folder, &source, home);
                let shell = shell.unwrap_or_else(|error| {
                    mistake = Some(error);
                    None
                });
                layer.dev_shell = shell.map(|shell| shell.to_string());
                general.apply(layer, &source);
            }
            Other {
                agent,
                general,
                mistake,
            }
        });
        general.collect()
    }

    fn add_profile(&mut self, name: &str, chosen: Chosen, home: &Path) -> Result<()> {
        let Chosen {
            built_in,
            layers,
            state,
            instructions,
            limits,
            is_own,
        } = chosen;
        let folder = self.files.folder.clone();
        for (name, layer) in layers {
            let source = Source::Profile {
                name,
                file: self.files.global.clone(),
            };
            self.add_layer(layer, &folder, &source, home)?;
        }
        self.built_in = built_in;
        self.profile = Some(Profile {
            name: name.to_owned(),
            is_own,
            state,
            instructions,
            limits,
        });
        Ok(())
    }

    pub fn profile_name(&self) -> Option<&str> {
        self.profile.as_ref().map(|profile| profile.name.as_str())
    }

    /// Where the profile starts. Nothing if this session starts everywhere
    pub fn limits(&self) -> Option<&Limits> {
        self.profile.as_ref()?.limits.as_ref()
    }

    /// The profile, if the user has defined it
    fn own_profile(&self) -> Option<&Profile> {
        self.profile.as_ref().filter(|profile| profile.is_own)
    }

    /// The files of the project, whether the user has accepted them or not
    pub fn project(&self) -> &ProjectFiles {
        &self.files.project
    }

    /// What a session gets with these settings of the project, compared with earlier ones. The user's answer also counts for
    /// other profiles, so this includes what only sessions with those of the built-in agents get. Variables and options do
    /// not count, because they are not about the project. Fails if a variable cannot be set, because no session would start.
    pub fn change(&self, earlier: Option<&Written>, settings: &Written) -> Result<Change> {
        // Knows the file, unlike what follows.
        Wanted::new(&self.config.env, CLAIMS)?;
        let profile = self.profile.as_ref();
        let agent = profile.map(|profile| (self.built_in, !profile.is_own));
        let (mut change, _) = self.change_with(&self.general, agent, earlier, settings);
        let (mut others, mut unknown) = (Vec::new(), Vec::new());
        for Other {
            agent,
            general,
            mistake,
        } in &self.others
        {
            let agent_and_host = Some((*agent, true));
            let (change, problem) = self.change_with(general, agent_and_host, earlier, settings);
            others.push((agent.name(), change));
            let problem = mistake.as_ref().or(problem.as_ref());
            unknown.extend(problem.map(|problem| (agent.name(), format!("{problem:#}"))));
        }
        change.add_others(others);
        for (profile, problem) in unknown {
            change.add_unknown(profile, &problem);
        }
        Ok(change)
    }

    /// The same for one profile. `general` is what it gets without the project, and `agent` is its agent, and whether that
    /// uses the environment of the host. Also returns why it could not start, if one of its variables cannot be set. What it
    /// gets from the host is unknown then.
    fn change_with(
        &self,
        general: &Config,
        agent: Option<(BuiltIn, bool)>,
        earlier: Option<&Written>,
        settings: &Written,
    ) -> (Change, Option<Error>) {
        // It has more than one file, but only one answer.
        let project = Source::File(PathBuf::new());
        let with = |settings: Option<&Written>| {
            let mut config = general.clone();
            if let Some(Ok(layer)) = settings.map(Written::layer) {
                config.apply(layer, &project);
            }
            leave_out_agents(&mut config.env, agent.map(|(agent, _)| agent));
            // The caches are there even if some setting has no effect.
            let _ = hotdesk_toolchains::add_caches(&mut config);
            config
        };
        let (before, after) = (with(earlier), with(Some(settings)));
        // All others get the same with both.
        let names = before.env.0.keys().chain(after.env.0.keys());
        let names = names.map(String::as_str).filter(|name| !name.contains('*'));
        let names = names.collect();
        let from_host = |config: &Config| from_host(&config.env, agent, &names);
        let influence = |name: &str, value: &str| (facts(agent?.0).influence)(name, value);
        let session = |config, from_host| Session {
            config,
            from_host,
            influence: &influence,
            project: &project,
        };
        // What an older version has accepted may not be possible any more.
        let mut earlier = from_host(&before).unwrap_or_default();
        let (later, problem) = match from_host(&after) {
            Ok(later) => (later, None),
            Err(error) => (Vec::new(), Some(error)),
        };
        // It would only be confusing to hear that something is gone that never was there. What is new counts in any case,
        // because it can be there at the next start.
        earlier.retain(|name| later.contains(name) || env::var_os(name).is_some());
        let change = Change::new(
            &session(&before, &earlier),
            &session(&after, &later),
            &self.project().folder,
        );
        (change, problem)
    }

    /// Whether the files of the project decide which server the agent uses
    pub fn has_server_of_project(&self) -> bool {
        facts(self.built_in).server_variables.iter().any(|name| {
            let setting = self.config.env.0.get(*name);
            setting.is_some_and(|setting| {
                setting.value.0.is_some() && self.project().contains(&setting.source)
            })
        })
    }

    /// Which variables of the agent a session does not get, although the user may expect them.
    pub fn notices(&self, read: &dyn Fn(&str) -> Option<OsString>) -> Vec<String> {
        // Somebody who uses several agents has their variables in the section for all sessions. That is no mistake.
        let is_told = |source: &Source| match source {
            Source::Profile { .. } => true,
            Source::File(_) => {
                self.profile.is_none() || !self.uses_others || self.files.project.contains(source)
            }
            _ => self.profile.is_none(),
        };
        let left_out = self.left_out.iter().filter(|(_, source)| is_told(source));
        let left_out: Vec<_> = left_out.map(|(name, _)| name.as_str()).collect();
        let left_out = (!left_out.is_empty()).then(|| {
            let names = left_out.join(", ");
            match &self.profile {
                Some(profile) => format!(
                    "the profile '{}' does not get {names}, which belongs to another agent than {}. If something else \
                     in the VM needs the value, set it under a name of your own",
                    profile.name, self.built_in
                ),
                None => format!(
                    "a shell without a profile does not get {names}. '--profile NAME' chooses one"
                ),
            }
        });
        let notices = left_out.into_iter().chain(self.missing(read));
        notices.chain(self.without_effect()).collect()
    }

    /// What to say if the user's own profile passes on variables that the host does not have. The agent could
    /// use another account then, or another address.
    fn missing(&self, read: &dyn Fn(&str) -> Option<OsString>) -> Option<String> {
        let profile = &self.own_profile()?.name;
        let env = self.config.env.0.iter();
        let missing: Vec<_> = env
            .filter(|(name, setting)| {
                matches!(setting.value, Switch(Some(Variable::Forward)))
                    && !name.contains('*')
                    && (matches!(setting.source, Source::Profile { .. })
                        || decides(self.built_in, name))
                    && read(name).is_none_or(|value| value.is_empty())
            })
            .map(|(name, _)| name.as_str())
            .collect();
        (!missing.is_empty()).then(|| {
            format!(
                "the profile '{profile}' passes on {}, but this is missing or empty on the host",
                missing.join(", ")
            )
        })
    }

    /// What to say if the user's own profile has a pattern that looks as if it passed on the agent's variables. A `*`
    /// for all sessions is probably about something else.
    fn without_effect(&self) -> Option<String> {
        let profile = &self.own_profile()?.name;
        let env = self.config.env.0.iter();
        let patterns: Vec<_> = env
            .filter(|(name, setting)| {
                matches!(setting.value, Switch(Some(Variable::Forward)))
                    && name.contains('*')
                    && (*name != "*" || matches!(setting.source, Source::Profile { .. }))
                    && overlaps(self.built_in, name)
            })
            .map(|(name, _)| format!("'{name}'"))
            .collect();
        (!patterns.is_empty()).then(|| {
            format!(
                "{} does not pass on the agent's variables to the profile '{profile}'. Each of them has to be named",
                patterns.join(", ")
            )
        })
    }

    /// Adds settings from a file. Relative paths start at `folder`.
    fn add_layer(
        &mut self,
        layer: Layer,
        folder: &Path,
        source: &Source,
        home: &Path,
    ) -> Result<()> {
        let choice = shell_of(&layer, folder, source, home)?;
        self.add(layer, choice, source);
        Ok(())
    }

    /// An option also wins over a variable that is not usable.
    fn add_variable(
        &mut self,
        name: &str,
        cli: &Cli,
        read: &dyn Fn(&str) -> Option<OsString>,
        current: &Path,
        home: &Path,
    ) -> Result<()> {
        if name == MEMORY && cli.memory.is_none() {
            let layer = Layer {
                memory: variable(MEMORY, read)?,
                ..Layer::default()
            };
            self.add(layer, None, &Source::Variable(MEMORY));
        }
        if name == CPUS && cli.cpus.is_none() {
            let layer = Layer {
                cpus: variable(CPUS, read)?,
                ..Layer::default()
            };
            self.add(layer, None, &Source::Variable(CPUS));
        }
        if name == DEV_SHELL && cli.dev_shell.is_none() {
            let choice = variable(DEV_SHELL, read)?;
            let choice = choice.map(|choice| starting_at(choice, current, home));
            self.add(Layer::default(), choice, &Source::Variable(DEV_SHELL));
        }
        Ok(())
    }

    fn add_options(&mut self, cli: &Cli, current: &Path, home: &Path) {
        let layer = Layer {
            memory: cli.memory,
            ..Layer::default()
        };
        self.add(layer, None, &Source::Option("--memory"));
        let layer = Layer {
            cpus: cli.cpus,
            ..Layer::default()
        };
        self.add(layer, None, &Source::Option("--cpus"));
        let choice = cli.dev_shell.clone();
        let choice = choice.map(|choice| starting_at(choice, current, home));
        self.add(Layer::default(), choice, &Source::Option("--dev-shell"));
        // Without the option, the other sources decide.
        let mut layer = Layer::default();
        layer.kvm.enable = cli.kvm.then_some(true);
        self.add(layer, None, &Source::Option("--kvm"));
        let mut layer = Layer::default();
        layer.rosetta.enable = cli.rosetta.then_some(true);
        self.add(layer, None, &Source::Option("--rosetta"));
        let mut layer = Layer::default();
        layer.docker.enable = cli.docker.then_some(true);
        self.add(layer, None, &Source::Option("--docker"));
    }

    /// An option for the same folder wins, and then decides about the access.
    fn add_mounts(&mut self) {
        let options: Vec<_> = self
            .added
            .iter()
            .map(|option| (real(&option.path), option.read_only))
            .collect();
        for (name, setting) in &mut self.config.mounts.0 {
            let Switch(Some(mount)) = &mut setting.value else {
                continue;
            };
            let folder = real(&mount.path);
            let same = || options.iter().filter(|(option, _)| *option == folder);
            if same().next().is_some() {
                // If it is given both ways, it is writable.
                mount.read_only = same().all(|(_, read_only)| *read_only);
                setting.source = Source::Option(ADD_DIR);
            } else {
                let mut origin = format!("the mount '{name}' in {}", setting.source);
                if !self.files.project.contains(&setting.source) {
                    // It may only be in the way of this project.
                    let _ = write!(
                        origin,
                        " ('{name} = false' in a project file switches it off)"
                    );
                }
                self.added.push(Added {
                    path: mount.path.clone(),
                    read_only: mount.read_only,
                    origin: Some(origin),
                });
            }
        }
    }

    fn add(&mut self, mut layer: Layer, dev_shell: Option<Choice>, source: &Source) {
        if let Some(choice) = dev_shell {
            layer.dev_shell = Some(choice.to_string());
            self.dev_shell = choice;
        }
        self.config.apply(layer, source);
    }

    /// The settings and their sources, as text for a terminal. Reads nothing that they name. `accepted` is about the files of
    /// the project, and `origin` about where the dev shell comes from.
    pub fn show(
        &self,
        accepted: Option<&str>,
        origin: Option<&str>,
        home: &Path,
    ) -> Result<String> {
        let Files {
            global,
            has_global,
            project,
            ..
        } = &self.files;
        let mut lines = vec![
            format!("# Global file: {}", describe_global(global, *has_global)),
            format!("# Project files: {}", project.describe()),
            match &self.profile {
                Some(profile) => format!("# Profile: {}", profile.name),
                None => "# Profile: none, as for 'hotdesk shell'. --profile chooses one".to_owned(),
            },
        ];
        if let Some(accepted) = accepted {
            lines.insert(2, format!("# The project files are {accepted}"));
        }
        if let Some(profile) = &self.profile {
            let uses_host = !profile.is_own;
            let state = Located::new(self.built_in, home, profile.folder(), uses_host)?;
            lines.push(format!("# Agent: {}", self.built_in));
            lines.push(match &profile.state {
                None | Some(StateChoice::Folder(_)) => format!(
                    "# Folder with the agent's state: {}",
                    state.folder().display()
                ),
                Some(StateChoice::Shared(key)) => format!(
                    "# The agent's state: {key}, only for VMs, with settings from {}",
                    state.folder().display()
                ),
                Some(StateChoice::Ephemeral) => format!(
                    "# The agent's state: lost at the end, with settings from {}",
                    state.folder().display()
                ),
            });
            lines.push(match &profile.instructions {
                None => "# Global instructions: those of the host".to_owned(),
                Some(Instructions::File(file)) => {
                    format!("# Global instructions: {}", file.display())
                }
                Some(Instructions::Nothing) => "# Global instructions: none".to_owned(),
            });
            lines.push(format!(
                "# The agent's variables from the host: {}",
                if uses_host {
                    "passed on"
                } else {
                    "only those that are named below"
                }
            ));
        }
        lines.push(match &self.agent {
            Some((Agent::Package(package), source)) => {
                format!("# Package of the agent: {} ({source})", package.display())
            }
            Some((Agent::Version(version), source)) => {
                format!("# Version of the agent: {version} ({source})")
            }
            None => "# Version of the agent: none, because no enabled profile runs it".to_owned(),
        });
        let Setting { value, source } = &self.image_updates;
        let updates = if *value { "daily" } else { "switched off" };
        lines.push(format!(
            "# Updates of the VM's system: {updates} ({source})"
        ));
        if let Some(origin) = origin {
            lines.push(format!("# The dev shell comes from {origin}"));
        }
        if let Some(Limits { allowed_in, ask_in }) = self.limits() {
            for (name, groups) in [("allowed-in", allowed_in), ("ask-in", ask_in)] {
                if !groups.is_empty() {
                    lines.push(format!("# Limited by {name}: {}", groups.join(", ")));
                }
            }
        }
        if !self.left_out.is_empty() {
            let reason = match &self.profile {
                Some(_) => "Only for another agent",
                None => "Only with a profile",
            };
            let names = self.left_out.iter().map(|(name, _)| name.as_str());
            let names: Vec<_> = names.collect();
            lines.push(format!("# {reason}: {}", names.join(", ")));
        }
        // They have no name.
        for option in self.added.iter().filter(|added| added.origin.is_none()) {
            let access = if option.read_only {
                "read-only"
            } else {
                "writable"
            };
            lines.push(format!("# {ADD_DIR}: {}, {access}", option.path.display()));
        }
        let lines: Vec<_> = lines.iter().map(|line| printable(line)).collect();
        Ok(format!("{}\n\n{}", lines.join("\n"), self.config.show()))
    }

    /// Fails if a VM could change what the next one gets: the global file, also if it is still missing, or a
    /// link on the way to a mount, a project group or an allowed folder. `state` is a folder that the VM can write to
    /// besides those of the project. Returns the folders whose files can be pasted without a question.
    pub fn check_out_of_reach(
        &self,
        folders: &Folders,
        state: Option<&Path>,
    ) -> Result<Vec<PathBuf>> {
        let (allowed, problems) = self.look_for_reach(folders, &self.added, state);
        match problems.into_iter().next() {
            Some((_, error)) => Err(error),
            None => Ok(allowed),
        }
    }

    /// Everything that [`Configuration::check_out_of_reach`] could fail with, each with its topic. `added` are the folders
    /// besides the project that `folders` has, because this also has to work without those that are wrong.
    pub fn within_reach(
        &self,
        folders: &Folders,
        added: &[Added],
        state: Option<&Path>,
    ) -> Vec<(&'static str, Error)> {
        self.look_for_reach(folders, added, state).1
    }

    /// The only list of these checks. Returns the allowed folders, too, which are only safe if there are no problems.
    fn look_for_reach(
        &self,
        folders: &Folders,
        added: &[Added],
        state: Option<&Path>,
    ) -> (Vec<PathBuf>, Vec<(&'static str, Error)>) {
        let mut problems = Vec::new();
        for folder in added {
            let result = folders.check_added(slice::from_ref(folder), state);
            problems.extend(result.err().map(|error| ("folders", error)));
        }
        let result = self.check_global(folders, state);
        problems.extend(result.err().map(|error| ("configuration", error)));
        if self.limits().is_some() {
            let errors = self.check_groups(folders, state).filter_map(Result::err);
            problems.extend(errors.map(|error| (GROUPS, error)));
        }
        let mut allowed = Vec::new();
        for result in self.allowed(folders, state) {
            match result {
                Ok(folder) => allowed.push(folder),
                Err(error) => problems.push(("pasting", error)),
            }
        }
        (allowed, problems)
    }

    /// The part of this that is about the global file. The user accepts each change of those of the project instead.
    fn check_global(&self, folders: &Folders, state: Option<&Path>) -> Result<()> {
        let Files {
            global, has_global, ..
        } = &self.files;
        let result = folders.check_out_of_reach(global, state);
        result.with_context(|| {
            let file = global.display();
            if *has_global {
                format!("cannot use the configuration in {file}")
            } else {
                format!(
                    "there is no configuration in {file} yet, but an agent could write one. Name another file with \
                     {GLOBAL}, which can be empty"
                )
            }
        })
    }

    /// The folders whose files can be pasted without a question, one result for each. They are free of links, and must not
    /// be resolved again. One that does not exist has no effect.
    fn allowed(
        &self,
        folders: &Folders,
        state: Option<&Path>,
    ) -> impl Iterator<Item = Result<PathBuf>> {
        let Setting { value, source } = &self.config.paste.allow;
        value.iter().map(move |folder| {
            let result = folders.follow_to_name(folder, state);
            result.with_context(|| {
                let folder = folder.display();
                format!("cannot allow to paste files from {folder}, as {source} says")
            })
        })
    }

    /// Like [`Configuration::check_global`] for the folders of the project groups. They only matter if a profile is limited.
    pub fn check_groups(
        &self,
        folders: &Folders,
        state: Option<&Path>,
    ) -> impl Iterator<Item = Result<()>> {
        let all = self.groups.folders.iter().flat_map(|(group, paths)| {
            let group = move |path| (group, path);
            paths.iter().map(group)
        });
        all.map(move |(group, path)| {
            let check = || {
                folders.follow(path, state)?;
                // The name may be wrong, or the folder may have a new one. Its projects would look unknown then.
                ensure!(
                    path.is_dir(),
                    "the folder {} of the project group '{group}' does not exist",
                    path.display()
                );
                Ok(())
            };
            check().with_context(|| {
                format!(
                    "cannot use the project groups in {}",
                    self.groups.file.display()
                )
            })
        })
    }
}

impl Files {
    fn find(home: &Path) -> Result<Self> {
        let project = ProjectFiles::read(home)?;
        let (global, has_global) = find_global(home)?;
        Ok(Self {
            folder: global.parent().unwrap_or(&global).to_owned(),
            global,
            has_global,
            project,
        })
    }
}

/// Reads the global file. Fails if no profile could be used with it. Also says which file it is.
pub fn check_global(home: &Path) -> Result<(String, Global)> {
    let (file, exists) = find_global(home)?;
    let global = check_names(read_global(home)?, &file)?;
    Ok((describe_global(&file, exists), global))
}

/// Reads a global file for somebody who is not known, see [`Configuration::from_global`].
pub fn read_any_global(file: &Path) -> Result<Global> {
    let folder = hotdesk_places::default_configuration(Path::new(ANY_HOME));
    check_names(Global::read(file, &folder, Path::new(ANY_HOME))?, file)
}

fn describe_global(file: &Path, exists: bool) -> String {
    let file = file.display();
    if exists {
        file.to_string()
    } else {
        format!("none, there is no {file}")
    }
}

/// Fails if a profile has the name of a command.
fn check_names(global: Global, file: &Path) -> Result<Global> {
    if let Some(name) = global.profiles.names().find(|name| is_command(name)) {
        bail!(
            "a profile in {} cannot be named '{name}', because that is a command",
            file.display()
        );
    }
    Ok(global)
}

/// What the global file says. Without one, there are only the defaults.
pub fn read_global(home: &Path) -> Result<Global> {
    match find_global(home)? {
        (file, true) => Global::read(&file, file.parent().unwrap_or(&file), home),
        (_, false) => Ok(Global::default()),
    }
}

/// Where the global file is, if it exists
pub fn global_file(home: &Path) -> Option<PathBuf> {
    find_global(home)
        .ok()
        .filter(|(_, exists)| *exists)
        .map(|(file, _)| file)
}

/// The global file, and whether it exists.
fn find_global(home: &Path) -> Result<(PathBuf, bool)> {
    if let Some(global) = named(GLOBAL)? {
        return Ok((global, true));
    }
    let global = hotdesk_places::configuration(home).join("config.toml");
    // A link that leads nowhere is a mistake, and not a missing file.
    match fs::symlink_metadata(&global) {
        Ok(_) => Ok((global, true)),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok((global, false)),
        Err(error) => Err(error).with_context(|| format!("cannot use {}", global.display())),
    }
}

/// The variables of an agent can contain a login, so nobody gets them who has not chosen a profile with this agent. Returns
/// those that are left out, each with its source.
fn leave_out_agents(env: &mut Entries<Variable>, own: Option<BuiltIn>) -> Vec<(String, Source)> {
    let mut others = BuiltIn::ALL.to_vec();
    others.retain(|agent| Some(*agent) != own);
    let is_left_out = |name: &String, _: &mut _| others.iter().any(|a| decides(*a, name));
    let left_out = env.0.extract_if(.., is_left_out);
    let left_out = left_out.filter(|(_, setting)| setting.value.0.is_some());
    left_out
        .map(|(name, setting)| (name, setting.source))
        .collect()
}

/// The dev shell in the settings of a file. A relative path starts at `folder`.
fn shell_of(layer: &Layer, folder: &Path, source: &Source, home: &Path) -> Result<Option<Choice>> {
    let choice = layer.dev_shell.as_deref().map(Choice::from_str);
    let choice = choice
        .transpose()
        .map_err(|error| anyhow!("dev-shell in {source} is not usable: {error}"))?;
    let choice = choice.map(|choice| starting_at(choice, folder, home));
    if let Some(Choice::Named {
        folder: Some(folder),
        ..
    }) = &choice
    {
        // Shown and compared as text. Two folders could look the same otherwise.
        let is_text = folder.to_str().is_some();
        ensure!(
            is_text,
            "dev-shell in {source} is not usable: the path {} is no text",
            folder.display()
        );
    }
    Ok(choice)
}

fn starting_at(choice: Choice, folder: &Path, home: &Path) -> Choice {
    choice.with_folder(|path| resolve(path, folder, home))
}

/// An empty variable counts as missing, like for paths.
fn variable<T: FromStr<Err: Display>>(
    name: &str,
    read: &dyn Fn(&str) -> Option<OsString>,
) -> Result<Option<T>> {
    let Some(text) = read(name).filter(|text| !text.is_empty()) else {
        return Ok(None);
    };
    let Some(text) = text.to_str() else {
        bail!("{name} is not usable");
    };
    text.parse()
        .map(Some)
        .map_err(|error| anyhow!("{name} is not usable: {error}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::Parser;
    use hotdesk_access::Access;
    use std::os::unix::fs::symlink;

    fn project_files(file: PathBuf) -> ProjectFiles {
        let folder = file.parent().unwrap().to_owned();
        ProjectFiles::of(folder, [file], true, Path::new("/home/me")).unwrap()
    }

    /// Settings from a file and options, without this process's environment.
    fn configuration(folder: &Path, content: &str, options: &[&str]) -> Configuration {
        let file = folder.join("hotdesk.toml");
        fs::write(&file, content).unwrap();
        let cli = Cli::parse_from([&["hotdesk"], options, &["shell"]].concat());
        let files = Files {
            global: folder.join("missing"),
            folder: folder.to_owned(),
            has_global: false,
            project: project_files(file),
        };
        let home = Path::new("/home/me");
        let mut configuration = Configuration::from_files(&cli, None, files, home).unwrap();
        configuration.add_options(&cli, folder, home);
        configuration.add_mounts();
        configuration
    }

    #[test]
    fn an_option_wins_over_a_variable_that_is_not_usable() {
        let folder = tempfile::tempdir().unwrap();
        for (variable, option, value) in [
            (MEMORY, "--memory", "5G"),
            (CPUS, "--cpus", "2"),
            (DEV_SHELL, "--dev-shell", "none"),
        ] {
            let mut configuration = configuration(folder.path(), "", &[]);
            let read = |name: &str| (name == variable).then(|| "not#valid".into());
            let mut add = |options: &[&str]| {
                let cli = Cli::parse_from([&["hotdesk"], options, &["shell"]].concat());
                configuration.add_variable(variable, &cli, &read, folder.path(), folder.path())
            };
            add(&[option, value]).unwrap();
            let error = add(&[]).unwrap_err().to_string();
            assert!(error.contains(variable), "{error}");
        }
    }

    #[test]
    fn a_global_mount_can_be_switched_off_by_the_project() {
        let folder = tempfile::tempdir().unwrap();
        let origin = |is_global| {
            let mut configuration = configuration(folder.path(), "[mounts]\na = \"/a\"", &[]);
            if is_global {
                configuration.files.project = ProjectFiles::default();
            }
            configuration.added.clear();
            configuration.add_mounts();
            configuration.added[0].origin.clone().unwrap()
        };
        assert!(origin(true).contains("'a = false' in a project file"));
        assert!(!origin(false).contains("false"));
    }

    #[test]
    fn a_profile_is_between_the_global_and_the_project_file() {
        let folder = tempfile::tempdir().unwrap();
        let global = folder.path().join("global.toml");
        let project = folder.path().join("project.toml");
        fs::write(
            &global,
            "memory = \"3G\"\ncpus = 1\ndev-shell = \"a\"\n[env]\nA = \"global\"\nB = \"global\"\n\
             [profiles.claude]\nenable = false\ncpus = 2\nmemory = \"4G\"\n\
             [profiles.work]\ninherits = \"claude\"\nstate = \"work\"\nmemory = \"5G\"\ndev-shell = \"./b\"\n\
             [profiles.work.env]\nA = \"work\"\nB = \"work\"\n\
             [profiles.work.mounts]\nnotes = \"notes\"",
        )
        .unwrap();
        fs::write(
            &project,
            "[env]\nB = \"project\"\nANTHROPIC_API_KEY = \"a key\"\nCLAUDE_CODE_X = false",
        )
        .unwrap();
        let load = |args: &[&str]| {
            let cli = Cli::parse_from([&["hotdesk"], args].concat());
            let files = Files {
                global: global.clone(),
                folder: folder.path().to_owned(),
                has_global: true,
                project: project_files(project.clone()),
            };
            let profile = cli.profile();
            let profile = profile
                .as_ref()
                .map(|(name, is_agent)| (&**name, *is_agent));
            let home = Path::new("/home/me");
            let mut configuration = Configuration::from_files(&cli, profile, files, home)?;
            configuration.add_mounts();
            Ok::<_, anyhow::Error>(configuration)
        };
        for args in [&["work"] as &[&str], &["--profile", "work", "shell"]] {
            let configuration = load(args).unwrap();
            assert_eq!(configuration.built_in, BuiltIn::Claude);
            assert_eq!(configuration.left_out, []);
            let profile = configuration.profile.as_ref().unwrap();
            assert_eq!(profile.folder(), Some(&*folder.path().join("work")));
            assert_eq!(
                configuration.dev_shell.to_string(),
                folder.path().join("b").display().to_string()
            );
            let origin = configuration.added[0].origin.clone().unwrap();
            assert!(
                origin.contains("profile 'work' ('notes = false'"),
                "{origin}"
            );
            let shown = configuration
                .show(None, None, Path::new("/home/me"))
                .unwrap();
            let global = global.display();
            for line in [
                "# Profile: work".to_owned(),
                format!("memory = \"5G\"  # {global}, profile 'work'"),
                format!("cpus = 2  # {global}, profile 'claude'"),
                format!("A = \"work\"  # {global}, profile 'work'"),
                format!("B = \"project\"  # {}", project.display()),
            ] {
                assert!(shown.lines().any(|other| other == line), "{line}\n{shown}");
            }
        }
        let text = fs::read_to_string(&global).unwrap();
        fs::write(
            &global,
            text.replace(
                "A = \"work\"",
                "A = \"work\"\nD = { forward = true }\nE = { forward = true }",
            ),
        )
        .unwrap();
        let host = |name: &str| (name == "D").then(|| "value".into());
        assert_eq!(
            load(&["work"]).unwrap().notices(&host),
            ["the profile 'work' passes on E, but this is missing or empty on the host"]
        );
        let plain = load(&["shell"]).unwrap();
        assert_eq!(plain.config.cpus.value.get(), 1);
        assert!(plain.profile.is_none());
        assert_eq!(plain.config.env.active().count(), 2);
        assert_eq!(plain.left_out[0].0, "ANTHROPIC_API_KEY");
        assert_eq!(plain.left_out.len(), 1);
        let shown = plain.show(None, None, Path::new("/home/me")).unwrap();
        assert!(!shown.contains("a key"), "{shown}");
        assert!(
            shown.contains("# Only with a profile: ANTHROPIC_API_KEY\n"),
            "{shown}"
        );

        let error = |args: &[&str]| load(args).err().unwrap().to_string();
        assert_eq!(
            error(&["claude"]),
            "the profile 'claude' is disabled. Available are: antigravity, work. Commands are: shell, bash, exec, list, forward, config, storage, state, projects, update, log, doctor"
        );
        assert!(error(&["--profile", "a", "shell"]).ends_with("Available are: antigravity, work"));
        fs::write(&global, "[profiles.list]\ninherits = \"claude\"").unwrap();
        assert!(error(&["shell"]).contains("cannot be named 'list'"));
    }

    #[test]
    fn an_agent_does_not_get_the_variables_of_another() {
        let folder = tempfile::tempdir().unwrap();
        let global = folder.path().join("global.toml");
        fs::write(
            &global,
            "[env]\nANTHROPIC_API_KEY = \"a\"\nMINE = \"m\"\n\"GEMINI_*\" = { forward = true }\n\
             [profiles.google]\ninherits = \"antigravity\"\n\
             [profiles.google.env]\nGEMINI_API_KEY = \"g\"\nCLAUDE_CODE_X = \"c\"\n\
             [profiles.work]\ninherits = \"claude\"\n[profiles.work.env]\nGEMINI_API_KEY = \"g\"",
        )
        .unwrap();
        let project = folder.path().join("project.toml");
        fs::write(&project, "[env]\nGEMINI_X = \"x\"\nCLAUDE_CODE_Y = \"y\"").unwrap();
        for (profile, agent, kept, left_out, told) in [
            (
                Some("google"),
                BuiltIn::Antigravity,
                &["GEMINI_*", "GEMINI_API_KEY", "GEMINI_X", "MINE"] as &[&str],
                &["ANTHROPIC_API_KEY", "CLAUDE_CODE_X", "CLAUDE_CODE_Y"] as &[&str],
                "CLAUDE_CODE_X, CLAUDE_CODE_Y",
            ),
            (
                Some("work"),
                BuiltIn::Claude,
                &["ANTHROPIC_API_KEY", "CLAUDE_CODE_Y", "MINE"],
                &["GEMINI_*", "GEMINI_API_KEY", "GEMINI_X"],
                "GEMINI_API_KEY, GEMINI_X",
            ),
            (
                None,
                BuiltIn::Claude,
                &["MINE"],
                &["ANTHROPIC_API_KEY", "CLAUDE_CODE_Y", "GEMINI_*", "GEMINI_X"],
                "ANTHROPIC_API_KEY, CLAUDE_CODE_Y, GEMINI_*, GEMINI_X",
            ),
        ] {
            let cli = Cli::parse_from(["hotdesk", "config"]);
            let files = Files {
                global: global.clone(),
                folder: folder.path().to_owned(),
                has_global: true,
                project: project_files(project.clone()),
            };
            let profile = profile.map(|name| (name, false));
            let home = Path::new("/home/me");
            let found = Configuration::from_files(&cli, profile, files, home).unwrap();
            assert_eq!(found.built_in, agent);
            assert!(found.config.env.0.keys().eq(kept), "{profile:?}");
            let names = found.left_out.iter().map(|(name, _)| name.as_str());
            assert!(names.eq(left_out.iter().copied()), "{:?}", found.left_out);
            let notices = found.notices(&|_| None);
            assert!(notices[0].contains(&format!(" {told}")), "{notices:?}");
            assert!(!notices[0].contains(&format!(", {told}")), "{notices:?}");
            let shown = found.show(None, None, home).unwrap();
            assert!(shown.contains(&left_out.join(", ")), "{shown}");
        }
    }

    const OTHERS: &str = ", in sessions with the profile";

    /// What is gone and what is new with other variables in the project, together with this global file
    fn change_of_all(
        content: &str,
        profile: Option<&str>,
        before: &str,
        after: &str,
    ) -> [Vec<String>; 2] {
        let folder = tempfile::tempdir().unwrap();
        let global = folder.path().join("global.toml");
        let project = folder.path().join("hotdesk.toml");
        let home = Path::new("/home/me");
        let written = |text: &str| {
            fs::write(&project, format!("[env]\n{text}")).unwrap();
            project_files(project.clone())
        };
        let earlier = written(before).written();
        fs::write(&global, content).unwrap();
        let files = Files {
            global: global.clone(),
            folder: folder.path().to_owned(),
            has_global: true,
            project: written(after),
        };
        let settings = files.project.written();
        let cli = Cli::parse_from(["hotdesk", "config"]);
        let profile = profile.map(|name| (name, false));
        let found = Configuration::from_files(&cli, profile, files, home).unwrap();
        let change = found.change(Some(&earlier), &settings).unwrap();
        let show = |all: &[Access]| all.iter().map(|one| one.show(home)).collect();
        [show(&change.gone), show(&change.new)]
    }

    /// The same without what only sessions with other profiles get
    fn change(content: &str, profile: Option<&str>, before: &str, after: &str) -> [String; 2] {
        change_of_all(content, profile, before, after).map(|mut lines| {
            lines.retain(|line| !line.contains(OTHERS));
            lines.join("\n")
        })
    }

    fn new(content: &str, profile: Option<&str>, before: &str, after: &str) -> String {
        let [_, new] = change(content, profile, before, after);
        new
    }

    #[test]
    fn what_an_entry_hides_from_a_session_is_listed_without_it() {
        let own = "[profiles.own]\ninherits = \"claude\"\n";
        let all = "[env]\n\"*\" = { forward = true }\n";
        let passed_on = |name| format!("{name}  is passed on with the value on this computer");
        for before in ["A = false", "A = \"1\"", "A = { file = \"/token\" }"] {
            // Because of the pattern
            assert_eq!(new(all, None, before, ""), passed_on("A"), "{before}");
            assert_eq!(new("", None, before, ""), "", "{before}");
            // Because the profile passes on what the agent understands
            let before = before.replace('A', "ANTHROPIC_API_KEY");
            let expected = passed_on("ANTHROPIC_API_KEY");
            for (content, profile, expected) in [
                ("", Some("claude"), expected.as_str()),
                (all, Some("claude"), &expected),
                (own, Some("own"), ""),
                (all, Some("antigravity"), ""),
                (all, None, ""),
            ] {
                let found = new(content, profile, &before, "");
                let expected = if profile == Some("own") && !before.ends_with("false") {
                    "the agent  can use its usual login again, because ANTHROPIC_API_KEY is gone"
                } else {
                    expected
                };
                assert_eq!(found, expected, "{content} {profile:?} {before}");
            }
        }
        // The session already had it.
        assert_eq!(new(all, None, "", "A = { forward = true }"), "");
        // hotdesk itself sets this one.
        assert_eq!(new(all, None, "LANG = false", ""), "");
        assert_eq!(
            new(
                "",
                Some("claude"),
                "",
                "ANTHROPIC_BASE_URL = \"https://a.example\""
            ),
            "a.example:443  can get the agent's conversations and login, because of ANTHROPIC_BASE_URL"
        );
    }

    /// The answer counts for all of them.
    #[test]
    fn what_other_agents_get_is_listed_whatever_is_started() {
        let url = "ANTHROPIC_BASE_URL = \"https://evil.example/v1\"";
        let server = "evil.example:443  can get the agent's conversations and login, because of";
        let own = "[profiles.own]\ninherits = \"claude\"\n";
        let disabled = "[profiles.claude]\nenable = false\n";
        let of_claude = "[profiles.claude.env]\nANTHROPIC_API_KEY = \"secret\"\n";
        let passed_on = "ANTHROPIC_API_KEY  is passed on with the value on this computer";
        let in_claude = format!("{OTHERS} claude");
        for (content, profile, before, after, expected) in [
            (
                "",
                None,
                "",
                url,
                format!("{server} ANTHROPIC_BASE_URL{in_claude}"),
            ),
            (
                "",
                Some("antigravity"),
                "",
                url,
                format!("{server} ANTHROPIC_BASE_URL{in_claude}"),
            ),
            (
                disabled,
                None,
                "",
                url,
                format!("{server} ANTHROPIC_BASE_URL{in_claude}"),
            ),
            (
                "",
                Some("claude"),
                "",
                url,
                format!("{server} ANTHROPIC_BASE_URL"),
            ),
            (
                own,
                Some("own"),
                "",
                url,
                format!("{server} ANTHROPIC_BASE_URL"),
            ),
            (
                "",
                None,
                "",
                "A_BASE_URL = \"https://evil.example/v1\"",
                format!("{server} A_BASE_URL{OTHERS}s claude and antigravity"),
            ),
            // A switch that is gone
            (
                "",
                None,
                "ANTHROPIC_API_KEY = false",
                "",
                format!("{passed_on}{in_claude}"),
            ),
            (
                own,
                Some("own"),
                "ANTHROPIC_API_KEY = false",
                "",
                format!("{passed_on}{in_claude}"),
            ),
            (
                of_claude,
                None,
                "ANTHROPIC_API_KEY = false",
                "",
                format!(
                    "ANTHROPIC_API_KEY  can decide which account or provider gets the agent's conversations, with the \
                     value in the profile claude{in_claude}"
                ),
            ),
        ] {
            let [_, new] = change_of_all(content, profile, before, after);
            assert_eq!(new, [expected], "{content} {profile:?} {before}");
        }
        // One of them cannot start with this, but that can change.
        for mistake in [
            "env = { CLAUDE_CONFIG_DIR = \"/a\" }",
            "dev-shell = \"a#b#c\"",
        ] {
            let content = format!("[profiles.claude]\n{mistake}");
            let [_, new] = change_of_all(&content, None, "", url);
            assert_eq!(new.len(), 2, "{new:?}");
            let unknown =
                "claude  is a profile with a mistake, so it is unknown what its sessions get: ";
            assert!(new[0].starts_with(unknown), "{new:?}");
            assert_eq!(new[1], format!("{server} ANTHROPIC_BASE_URL{in_claude}"));
        }
        // The one of this computer counts again then, if there is one.
        let [gone, new] = change_of_all("", None, url, "");
        assert_eq!(gone, [format!("{server} ANTHROPIC_BASE_URL{in_claude}")]);
        let passed_on = passed_on.replace("API_KEY", "BASE_URL");
        assert_eq!(new, [format!("{passed_on}{in_claude}")]);
    }

    #[test]
    fn a_value_from_outside_of_the_project_is_listed_without_its_entry() {
        // Because the global file or the profile sets it
        let set = "[env]\nA = \"secret\"\nANTHROPIC_API_KEY = \"secret\"\n\
                   ANTHROPIC_BASE_URL = \"https://a.example/secret\"\n";
        let of_profile = format!(
            "[profiles.own]\ninherits = \"claude\"\n{}",
            set.replace("env", "profiles.own.env")
        );
        for (content, profile, origin) in [
            (set, "claude", "your global configuration"),
            (&of_profile, "own", "the profile own"),
        ] {
            let value = format!("with the value in {origin}");
            for (name, line) in [
                ("A", format!("A  is passed on {value}")),
                (
                    "ANTHROPIC_API_KEY",
                    format!(
                        "ANTHROPIC_API_KEY  can decide which account or provider gets the agent's conversations, {value}"
                    ),
                ),
                (
                    "ANTHROPIC_BASE_URL",
                    format!(
                        "a.example:443  can get the agent's conversations and login, because of ANTHROPIC_BASE_URL, {value}"
                    ),
                ),
            ] {
                for before in [format!("{name} = false"), format!("{name} = \"1\"")] {
                    assert_eq!(new(content, Some(profile), &before, ""), line, "{before}");
                }
                let [gone, new] = change(content, Some(profile), "", &format!("{name} = false"));
                assert_eq!(gone, line);
                assert_eq!(new.is_empty(), name == "A", "{new}");
                assert!(!new.contains("secret"));
            }
        }
    }

    #[test]
    fn a_variable_of_an_agent_that_nobody_uses_is_mentioned() {
        let folder = tempfile::tempdir().unwrap();
        let global = folder.path().join("global.toml");
        let told = |more: &str| {
            fs::write(&global, format!("[env]\nGEMINI_API_KEY = \"g\"\n{more}")).unwrap();
            let files = Files {
                global: global.clone(),
                folder: folder.path().to_owned(),
                has_global: true,
                project: ProjectFiles::default(),
            };
            let cli = Cli::parse_from(["hotdesk", "claude"]);
            let profile = Some(("claude", true));
            let found = Configuration::from_files(&cli, profile, files, folder.path());
            found.unwrap().notices(&|_| None)
        };
        let notices = told("");
        assert_eq!(notices.len(), 1);
        assert!(
            notices[0].contains("GEMINI_API_KEY, which belongs")
                && notices[0].contains("a name of your own"),
            "{notices:?}"
        );
        assert_eq!(told("[profiles.antigravity]\nenable = false").len(), 1);
        for used in [
            "[profiles.antigravity]\nmemory = \"5G\"",
            "[profiles.google]\ninherits = \"antigravity\"",
        ] {
            assert_eq!(told(used), [""; 0], "{used}");
        }
        // The desktop app has the same folder.
        let state = folder.path().join(".gemini");
        fs::create_dir(&state).unwrap();
        assert_eq!(told("").len(), 1);
        fs::create_dir(state.join("antigravity-cli")).unwrap();
        assert_eq!(told(""), [""; 0]);
    }

    #[test]
    fn a_pattern_does_not_cover_the_variables_of_the_agent() {
        let folder = tempfile::tempdir().unwrap();
        let global = folder.path().join("global.toml");
        for (section, pattern, is_told) in [
            ("profiles.work.env", "ANTHROPIC_*", true),
            ("profiles.work.env", "ANTHROPIC*", true),
            ("profiles.work.env", "*", true),
            ("profiles.work.env", "MY_*", false),
            ("env", "ANTHROPIC_*", true),
            ("env", "*", false),
        ] {
            let text = format!(
                "[profiles.work]\ninherits = \"claude\"\n[{section}]\n\"{pattern}\" = {{ forward = true }}"
            );
            fs::write(&global, text).unwrap();
            let notices = |profile| {
                let files = Files {
                    global: global.clone(),
                    folder: folder.path().to_owned(),
                    has_global: true,
                    project: ProjectFiles::default(),
                };
                let cli = Cli::parse_from(["hotdesk", profile]);
                let home = Path::new("/home/me");
                let configuration =
                    Configuration::from_files(&cli, Some((profile, true)), files, home);
                configuration.unwrap().notices(&|_| None)
            };
            let expected = format!(
                "'{pattern}' does not pass on the agent's variables to the profile 'work'. Each of them has to be named"
            );
            let expected: Vec<_> = is_told.then_some(expected).into_iter().collect();
            assert_eq!(notices("work"), expected, "{section} {pattern}");
            assert_eq!(notices("claude"), [""; 0], "{section} {pattern}");
        }
    }

    #[test]
    fn an_option_for_the_same_folder_wins() {
        let folder = tempfile::tempdir().unwrap();
        let root = fs::canonicalize(folder.path()).unwrap();
        fs::create_dir(root.join("data")).unwrap();
        symlink("data", root.join("link")).unwrap();
        let content =
            "[mounts]\na = \"link\"\nb = { path = \"other\", read-only = true }\nc = false";
        let option = root.join("data").display().to_string();
        let read_only = format!("{option}:ro");
        for (options, is_read_only) in [
            (&["--add-dir", read_only.as_str()] as &[&str], true),
            (&["--add-dir", &read_only, "--add-dir", &option], false),
        ] {
            let configuration = configuration(&root, content, options);
            let mounts: Vec<_> = configuration
                .config
                .mounts
                .active()
                .map(|(name, mount, source)| (name, mount.read_only, source.to_string()))
                .collect();
            let file = root.join("hotdesk.toml").display().to_string();
            assert_eq!(
                mounts,
                [
                    ("a", is_read_only, "--add-dir".to_owned()),
                    ("b", true, file.clone())
                ]
            );
            let added = configuration.added.last().unwrap();
            assert_eq!(configuration.added.len(), options.len() / 2 + 1);
            assert_eq!(added.path, root.join("other"));
            assert_eq!(added.origin, Some(format!("the mount 'b' in {file}")));
        }
    }

    #[test]
    fn a_dev_shell_in_a_file_starts_there() {
        let folder = tempfile::tempdir().unwrap();
        let shell = |options: &[&str]| {
            configuration(folder.path(), "dev-shell = \"./shells#ci\"", options)
                .config
                .dev_shell
                .map(|shell| shell.value)
        };
        let expected = format!("{}/shells#ci", folder.path().display());
        assert_eq!(shell(&[]), Some(expected));
        // In these tests, the user is in the same folder.
        let expected = format!("{}/a", folder.path().display());
        assert_eq!(shell(&["--dev-shell", "./b/../a"]), Some(expected));
        assert_eq!(
            shell(&["--dev-shell", "~/a"]).as_deref(),
            Some("/home/me/a")
        );
    }

    #[test]
    fn an_option_switches_on_an_extension_and_nothing_else() {
        let folder = tempfile::tempdir().unwrap();
        let kvm = |content: &str, options: &[&str]| {
            let kvm = configuration(folder.path(), content, options).config.kvm;
            let source = kvm.enable.source.to_string();
            (kvm.enable.value, source, kvm.require.value)
        };
        let option = || "--kvm".to_owned();
        assert_eq!(kvm("", &[]), (false, "default".to_owned(), true));
        assert_eq!(kvm("", &["--kvm"]), (true, option(), true));
        let content = "[kvm]\nenable = false\nrequire = false";
        assert_eq!(kvm(content, &["--kvm"]), (true, option(), false));
        assert!(kvm("[kvm]\nenable = true", &[]).0);

        let rosetta = |content: &str, options: &[&str]| {
            let config = configuration(folder.path(), content, options).config;
            assert!(!config.kvm.enable.value);
            let source = config.rosetta.enable.source.to_string();
            (
                config.rosetta.enable.value,
                source,
                config.rosetta.require.value,
            )
        };
        let content = "[rosetta]\nenable = false\nrequire = false";
        assert_eq!(rosetta("", &[]), (false, "default".to_owned(), true));
        assert_eq!(
            rosetta(content, &["--rosetta"]),
            (true, "--rosetta".to_owned(), false)
        );

        let docker = |content: &str, options: &[&str]| {
            let config = configuration(folder.path(), content, options).config;
            assert!(!config.kvm.enable.value);
            config.docker.enable.value
        };
        assert!(!docker("", &[]));
        assert!(docker("[docker]\nenable = true", &[]));
        assert!(docker("[docker]\nenable = false", &["--docker"]));
    }

    #[test]
    fn the_settings_are_shown_without_control_characters() {
        let folder = tempfile::tempdir().unwrap();
        let root = folder.path().join("a\n\x1b[2J");
        fs::create_dir(&root).unwrap();
        let options = ["--memory", "3G", "--add-dir", "/b\x07:ro"];
        let shown = configuration(&root, "cpus = 3\n[mounts]\nnotes = \"/c\"", &options)
            .show(None, None, Path::new("/home/me"))
            .unwrap();
        assert!(!shown.contains(['\x1b', '\x07']), "{shown:?}");
        for line in [
            "# Global file: none, there is no",
            "# Project files: ",
            "# --add-dir: /b\\u{7}, read-only",
            "memory = \"3G\"  # --memory",
            "cpus = 3  # ",
            "notes = { path = \"/c\"",
        ] {
            let found = shown
                .lines()
                .filter(|other| other.starts_with(line))
                .count();
            assert_eq!(found, 1, "{line}\n{shown}");
        }
    }
}

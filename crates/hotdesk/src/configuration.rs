//! Collects the settings of all sources. From here on, nobody has to know where they come from.

mod change;
mod global;
mod notices;
mod reach;
mod show;

use std::{
    env,
    ffi::OsString,
    fmt::{Display, Write},
    num::NonZeroU32,
    path::{Path, PathBuf},
    str::FromStr,
    thread::available_parallelism,
};

use anyhow::{Context, Error, Result, anyhow, bail, ensure};
use hotdesk_config::{
    Agent, BuiltIn, Chosen, Config, Entries, Global, Host, Instructions, Layer, Limits, Profiles,
    ReturnMemory, Setting, Source, State, StateChoice, Switch, Variable, resolve,
};
use hotdesk_dev_shell::Choice;
use hotdesk_folders::{Added, real};

use crate::{
    agent_state::is_used,
    cli::{COMMANDS, Cli, Wanted},
    known_agents::{decides, facts},
    project_files::ProjectFiles,
};
use global::{check_names, find_global};

pub use global::{
    GroupFolders, check_global, global_file, read_any_global, read_global, real_name,
};
pub use show::command;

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
    /// The profile that starts if the user names none. Nothing if there is none
    pub default_profile: Setting<Option<String>>,
    /// The agent of the profile. For a shell without one, that of the default profile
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
    /// Whether VMs give memory back while they run
    pub return_memory: Setting<ReturnMemory>,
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
        Self::load_profile(cli, &cli.profile(), home, &mut Err)
    }

    /// The same for any profile. `wrong` decides whether a
    /// variable that is not usable is an error or counts as missing.
    pub fn load_profile(
        cli: &Cli,
        profile: &Wanted,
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
        configuration.config.fit_to(host());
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
        Self::from_files(cli, &profile.into(), files, Path::new(ANY_HOME))
    }

    fn from_files(cli: &Cli, profile: &Wanted, files: Files, home: &Path) -> Result<Self> {
        let mut configuration = Self {
            config: Config::default(),
            dev_shell: Choice::default(),
            added: cli.added(),
            profile: None,
            default_profile: Setting {
                value: None,
                source: Source::Default,
            },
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
            return_memory: Setting {
                value: ReturnMemory::Auto,
                source: Source::Default,
            },
            general: Config::default(),
            others: Vec::new(),
            files,
        };
        // From general to specific
        let profiles = configuration.add_global(home)?;
        configuration.states = profiles.states().collect();
        configuration.default_profile = Setting {
            value: profiles.default_name().map(ToOwned::to_owned),
            source: if profiles.has_chosen_default() {
                Source::File(configuration.files.global.clone())
            } else {
                Source::Default
            },
        };
        let name =
            match profile {
                Wanted::Nothing => None,
                Wanted::Default => Some(profiles.default_name().with_context(|| {
                    match profiles.describe_enabled() {
                        all if all.is_empty() => "all profiles are disabled".to_owned(),
                        all => format!(
                            "there is no default profile. 'hotdesk NAME' starts one of these: {all}"
                        ),
                    }
                })?),
                // From here on, it only has one name.
                Wanted::Agent(word) | Wanted::Settings(word) => Some(profiles.resolve(word)),
            };
        configuration.built_in = profiles.built_in(name);
        configuration.others = configuration.of_others(&profiles, name, home);
        let file = &configuration.files.global;
        let source = |name: &str| Source::Profile {
            name: name.to_owned(),
            file: file.clone(),
        };
        let agent = profiles.agent(name);
        configuration.agent =
            agent.map(|(agent, name)| (agent, name.map_or(Source::Default, source)));
        let agents = profiles.agents();
        configuration.agents = agents
            .map(|(built_in, agent, name)| (built_in, agent.clone(), source(name)))
            .collect();
        if let Some(name) = name {
            let chosen = profiles.choose(name).map_err(|error| {
                if matches!(profile, Wanted::Agent(_)) {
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
            return_memory,
        } = check_names(Global::read(&path, &folder, home)?, &path)?;
        self.add_layer(layer, &folder, &Source::File(path.clone()), home)?;
        if let Some(value) = image_updates {
            self.image_updates = Setting {
                value,
                source: Source::File(path.clone()),
            };
        }
        if let Some(value) = return_memory {
            self.return_memory = Setting {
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
                layer.dev_shell = shell;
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

    /// Whether the files of the project decide which server the agent uses
    pub fn has_server_of_project(&self) -> bool {
        facts(self.built_in).server_variables.iter().any(|name| {
            let setting = self.config.env.0.get(*name);
            setting.is_some_and(|setting| {
                setting.value.0.is_some() && self.project().contains(&setting.source)
            })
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
            layer.dev_shell = Some(choice.clone());
            self.dev_shell = choice;
        }
        self.config.apply(layer, source);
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

/// This computer. One CPU is always possible.
fn host() -> Host {
    let cpus = available_parallelism().ok();
    let cpus = cpus.and_then(|cpus| NonZeroU32::try_from(cpus).ok());
    Host {
        cpus: cpus.unwrap_or(NonZeroU32::MIN),
        memory_mib: hotdesk_backend::host_memory_mib(),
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
    let choice = layer.dev_shell.clone();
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
    use std::{fs, os::unix::fs::symlink};

    pub(super) fn project_files(file: PathBuf) -> ProjectFiles {
        let folder = file.parent().unwrap().to_owned();
        ProjectFiles::of(folder, [file], true, Path::new("/home/me")).unwrap()
    }

    /// Settings from a file and options, without this process's environment.
    pub(super) fn configuration(folder: &Path, content: &str, options: &[&str]) -> Configuration {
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
        let mut configuration =
            Configuration::from_files(&cli, &Wanted::Nothing, files, home).unwrap();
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
            let home = Path::new("/home/me");
            let mut configuration = Configuration::from_files(&cli, &cli.profile(), files, home)?;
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
            "the profile 'claude' is disabled. Available are: antigravity (agy), work. Commands are: shell, bash, exec, list, forward, config, storage, state, projects, update, log, doctor"
        );
        assert!(
            error(&["--profile", "a", "shell"]).ends_with("Available are: antigravity (agy), work")
        );
        fs::write(&global, "[profiles.list]\ninherits = \"claude\"").unwrap();
        assert!(error(&["shell"]).contains("cannot be named 'list'"));
    }

    #[test]
    fn a_profile_has_one_name_however_it_is_started() {
        let folder = tempfile::tempdir().unwrap();
        let global = folder.path().join("global.toml");
        let load = |content: &str, args: &[&str]| {
            fs::write(&global, content).unwrap();
            let files = Files {
                global: global.clone(),
                folder: folder.path().to_owned(),
                has_global: true,
                project: ProjectFiles::default(),
            };
            let cli = Cli::parse_from([&["hotdesk"], args].concat());
            Configuration::from_files(&cli, &cli.profile(), files, Path::new("/home/me"))
        };
        let work = "[profiles.work]\ninherits = \"antigravity\"\naliases = [\"w\"]\n";
        let chosen = format!("default-profile = \"work\"\n{work}");
        for (content, args, name) in [
            ("", &[] as &[&str], "claude"),
            ("[profiles.claude]\nenable = false", &[], "antigravity"),
            ("", &["agy"], "antigravity"),
            (&chosen, &[], "work"),
            (work, &["w"], "work"),
            (work, &["--profile", "w", "shell"], "work"),
        ] {
            let found = load(content, args).unwrap();
            assert_eq!(found.profile_name(), Some(name), "{content} {args:?}");
        }
        // A shell has the agent, but not the login.
        let shell = load(&chosen, &["shell"]).unwrap();
        assert_eq!(shell.built_in, BuiltIn::Antigravity);
        assert!(shell.profile.is_none() && shell.agent.is_some());

        let none = format!("default-profile = false\n{work}");
        let error = load(&none, &[]).err().unwrap().to_string();
        let all = "starts one of these: antigravity (agy), claude, work (w)";
        assert!(error.ends_with(all), "{error}");
        assert!(load(&none, &["shell"]).unwrap().agent.is_none());
        let off = "[profiles.claude]\nenable = false\n[profiles.antigravity]\nenable = false";
        let error = load(off, &[]).err().unwrap().to_string();
        assert_eq!(error, "all profiles are disabled");
        let error = load("[profiles.claude]\naliases = [\"list\"]", &["shell"]);
        let error = error.err().unwrap().to_string();
        assert!(error.contains("cannot have the alias 'list'"), "{error}");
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
            let home = Path::new("/home/me");
            let found = Configuration::from_files(&cli, &profile.into(), files, home).unwrap();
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
                .map(|shell| shell.value.to_string())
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
}

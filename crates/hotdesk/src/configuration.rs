//! Collects the settings of all sources. From here on, nobody has to know where they come from.

use std::{
    collections::BTreeMap,
    env,
    ffi::OsString,
    fmt::{Display, Write},
    fs,
    io::ErrorKind,
    path::{Path, PathBuf},
    str::FromStr,
};

use anyhow::{Context, Result, anyhow, bail, ensure};
use hotdesk_config::{
    Chosen, Config, Global, Layer, Limits, Profiles, Source, Switch, Variable, resolve,
};
use hotdesk_dev_shell::Choice;
use hotdesk_folders::{Added, Folders, real};
use hotdesk_notice::printable;

use crate::{
    cli::{COMMANDS, Cli, is_command},
    settings::{existing, path},
};

const GLOBAL: &str = "HOTDESK_CONFIG";
const PROJECT: &str = "HOTDESK_PROJECT_CONFIG";

const MEMORY: &str = "HOTDESK_MEMORY";
const CPUS: &str = "HOTDESK_CPUS";
const DEV_SHELL: &str = "HOTDESK_DEV_SHELL";

const ADD_DIR: &str = "--add-dir";

pub struct Configuration {
    pub config: Config,
    /// The same as in `config`, but a relative folder starts at the right place.
    pub dev_shell: Choice,
    /// All folders besides the project: those from options, and the mounts of `config` that have not become
    /// one of them.
    pub added: Vec<Added>,
    /// The name of the profile that counts
    pub profile: Option<String>,
    /// Variables of an agent that a shell without a profile does not get, although the files set them
    pub left_out: Vec<String>,
    /// The folder with the agent's state, if the profile names one
    pub state: Option<PathBuf>,
    /// Whether the user has defined the profile. It then gets no variables of the agent from the host, unless the
    /// configuration names them.
    pub is_own_profile: bool,
    /// Where the profile starts. Nothing if it starts everywhere
    pub limits: Option<Limits>,
    pub groups: GroupFolders,
    files: Files,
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
    /// The usual one can be missing.
    has_global: bool,
    project: Option<PathBuf>,
}

impl Configuration {
    pub fn load(cli: &Cli, home: &Path) -> Result<Self> {
        let mut configuration = Self::from_files(cli, Files::find(home)?, home)?;
        let current = env::current_dir().context("cannot use the current folder")?;
        configuration.add_variables(cli, &|name| env::var_os(name), &current, home)?;
        configuration.add_options(cli, &current, home);
        configuration.add_mounts();
        Ok(configuration)
    }

    fn from_files(cli: &Cli, files: Files, home: &Path) -> Result<Self> {
        let mut configuration = Self {
            config: Config::default(),
            dev_shell: Choice::default(),
            added: cli.added(),
            profile: None,
            left_out: Vec::new(),
            state: None,
            is_own_profile: false,
            limits: None,
            groups: GroupFolders::default(),
            files,
        };
        // From general to specific
        let profiles = configuration.add_global(home)?;
        if let Some((name, is_agent)) = cli.profile() {
            let chosen = profiles.choose(&name).map_err(|error| {
                if is_agent {
                    anyhow!("{error}. Commands are: {}", COMMANDS.join(", "))
                } else {
                    error
                }
            })?;
            configuration.add_profile(&name, chosen, home)?;
        }
        if let Some(project) = configuration.files.project.clone() {
            let layer = Layer::read(&project, home)?;
            configuration.add_layer(layer, &project, &Source::File(project.clone()), home)?;
        }
        if configuration.profile.is_none() {
            configuration.leave_out_agent();
        }
        Ok(configuration)
    }

    /// Adds what the global file says for all sessions.
    fn add_global(&mut self, home: &Path) -> Result<Profiles> {
        if !self.files.has_global {
            return Ok(Profiles::default());
        }
        let path = self.files.global.clone();
        let Global {
            layer,
            profiles,
            groups,
        } = Global::read(&path, home)?;
        if let Some(name) = profiles.names().find(|name| is_command(name)) {
            bail!(
                "a profile in {} cannot be named '{name}', because that is a command",
                path.display()
            );
        }
        self.add_layer(layer, &path, &Source::File(path.clone()), home)?;
        self.groups = GroupFolders {
            file: path,
            folders: groups,
        };
        Ok(profiles)
    }

    fn add_profile(&mut self, name: &str, chosen: Chosen, home: &Path) -> Result<()> {
        let Chosen {
            layers,
            state,
            limits,
            is_own,
        } = chosen;
        let file = self.files.global.clone();
        for (name, layer) in layers {
            let source = Source::Profile {
                name,
                file: file.clone(),
            };
            self.add_layer(layer, &file, &source, home)?;
        }
        self.profile = Some(name.to_owned());
        self.state = state;
        self.limits = limits;
        self.is_own_profile = is_own;
        Ok(())
    }

    /// The variables of an agent can contain a login, so nobody gets them who has not chosen a profile.
    fn leave_out_agent(&mut self) {
        let variables = &mut self.config.env.0;
        for (name, setting) in variables.extract_if(.., |name, _| hotdesk_claude::decides(name)) {
            if setting.value.0.is_some() {
                self.left_out.push(name);
            }
        }
    }

    /// Which variables of the agent a session does not get, although the user may expect them.
    pub fn notices(&self, read: &dyn Fn(&str) -> Option<OsString>) -> Vec<String> {
        let left_out = (!self.left_out.is_empty()).then(|| {
            format!(
                "a shell without a profile does not get {}. '--profile NAME' chooses one",
                self.left_out.join(", ")
            )
        });
        let notices = left_out.into_iter().chain(self.missing(read));
        notices.chain(self.without_effect()).collect()
    }

    /// What to say if the user's own profile passes on variables that the host does not have. The agent could
    /// use another account then, or another address.
    fn missing(&self, read: &dyn Fn(&str) -> Option<OsString>) -> Option<String> {
        let profile = self.profile.as_ref().filter(|_| self.is_own_profile)?;
        let env = self.config.env.0.iter();
        let missing: Vec<_> = env
            .filter(|(name, setting)| {
                matches!(setting.value, Switch(Some(Variable::Forward)))
                    && !name.contains('*')
                    && (matches!(setting.source, Source::Profile { .. })
                        || hotdesk_claude::decides(name))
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
        let profile = self.profile.as_ref().filter(|_| self.is_own_profile)?;
        let env = self.config.env.0.iter();
        let patterns: Vec<_> = env
            .filter(|(name, setting)| {
                matches!(setting.value, Switch(Some(Variable::Forward)))
                    && name.contains('*')
                    && (*name != "*" || matches!(setting.source, Source::Profile { .. }))
                    && hotdesk_claude::overlaps(name)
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

    /// Adds settings from this file.
    fn add_layer(&mut self, layer: Layer, file: &Path, source: &Source, home: &Path) -> Result<()> {
        let choice = layer
            .dev_shell
            .as_deref()
            .map(Choice::from_str)
            .transpose()
            .map_err(|error| anyhow!("dev-shell in {source} is not usable: {error}"))?;
        let folder = file.parent().unwrap_or(file);
        let choice = choice.map(|choice| starting_at(choice, folder, home));
        self.add(layer, choice, source);
        Ok(())
    }

    /// An option also wins over a variable that is not usable.
    fn add_variables(
        &mut self,
        cli: &Cli,
        read: &dyn Fn(&str) -> Option<OsString>,
        current: &Path,
        home: &Path,
    ) -> Result<()> {
        if cli.memory.is_none() {
            let layer = Layer {
                memory: variable(MEMORY, read)?,
                ..Layer::default()
            };
            self.add(layer, None, &Source::Variable(MEMORY));
        }
        if cli.cpus.is_none() {
            let layer = Layer {
                cpus: variable(CPUS, read)?,
                ..Layer::default()
            };
            self.add(layer, None, &Source::Variable(CPUS));
        }
        if cli.dev_shell.is_none() {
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
    }

    /// An option for the same folder wins, and then decides about the access.
    fn add_mounts(&mut self) {
        let options: Vec<_> = self
            .added
            .iter()
            .map(|option| (real(&option.path), option.read_only))
            .collect();
        let project = self.files.project.clone().map(Source::File);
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
                if Some(&setting.source) != project.as_ref() {
                    // It may only be in the way of this project.
                    let _ = write!(
                        origin,
                        " ('{name} = false' in the project file switches it off)"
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

    /// The settings and their sources, as text for a terminal. Reads nothing that they name.
    pub fn show(&self, home: &Path) -> Result<String> {
        let Files {
            global,
            has_global,
            project,
        } = &self.files;
        let mut lines = vec![
            if *has_global {
                format!("# Global file: {}", global.display())
            } else {
                format!("# Global file: none, there is no {}", global.display())
            },
            match project {
                Some(file) => format!("# Project file: {}", file.display()),
                None => format!("# Project file: none, {PROJECT} is not set"),
            },
            match &self.profile {
                Some(name) => format!("# Profile: {name}"),
                None => "# Profile: none, as for 'hotdesk shell'. --profile chooses one".to_owned(),
            },
        ];
        if self.profile.is_some() {
            let uses_host = !self.is_own_profile;
            let state = hotdesk_claude::State::locate(home, self.state.as_deref(), uses_host)?;
            lines.push(format!(
                "# Folder with the agent's state: {}",
                state.folder.display()
            ));
            lines.push(format!(
                "# The agent's variables from the host: {}",
                if uses_host {
                    "passed on"
                } else {
                    "only those that are named below"
                }
            ));
        }
        if let Some(Limits { allowed_in, ask_in }) = &self.limits {
            for (name, groups) in [("allowed-in", allowed_in), ("ask-in", ask_in)] {
                if !groups.is_empty() {
                    lines.push(format!("# Limited by {name}: {}", groups.join(", ")));
                }
            }
        }
        if !self.left_out.is_empty() {
            lines.push(format!(
                "# Only with a profile: {}",
                self.left_out.join(", ")
            ));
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

    /// Fails if a VM could change what the next one gets: one of the files, also if it is still missing, or a
    /// link on the way to a mount or a project group. `state` is a folder that the VM can write to besides those
    /// of the project.
    pub fn check_out_of_reach(&self, folders: &Folders, state: Option<&Path>) -> Result<()> {
        folders.check_added(&self.added, state)?;
        let Files {
            global,
            has_global,
            project,
        } = &self.files;
        if !has_global {
            folders.check_out_of_reach(global, state).with_context(|| {
                format!(
                    "there is no configuration in {} yet, but an agent could write one. Name another file with \
                         {GLOBAL}, which can be empty",
                    global.display()
                )
            })?;
        }
        for file in has_global.then_some(global).into_iter().chain(project) {
            folders
                .check_out_of_reach(file, state)
                .with_context(|| format!("cannot use the configuration in {}", file.display()))?;
        }
        if self.limits.is_some() {
            for (group, path) in self.groups.folders.iter().flat_map(|(group, paths)| {
                let group = move |path| (group, path);
                paths.iter().map(group)
            }) {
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
                    format!("cannot use the project groups in {}", global.display())
                })?;
            }
        }
        Ok(())
    }
}

impl Files {
    fn find(home: &Path) -> Result<Self> {
        let project = named(PROJECT)?;
        let (global, has_global) = find_global(home)?;
        Ok(Self {
            global,
            has_global,
            project,
        })
    }
}

/// The file that a variable names. It must not be missing.
fn named(variable: &str) -> Result<Option<PathBuf>> {
    path(variable)?
        .map(|path| existing(variable, path))
        .transpose()
}

/// What the global file says. Without one, there are only the defaults.
pub fn read_global(home: &Path) -> Result<Global> {
    match find_global(home)? {
        (file, true) => Global::read(&file, home),
        (_, false) => Ok(Global::default()),
    }
}

/// The global file, and whether it exists.
fn find_global(home: &Path) -> Result<(PathBuf, bool)> {
    if let Some(global) = named(GLOBAL)? {
        return Ok((global, true));
    }
    let global = home.join(".config/hotdesk/config.toml");
    // A link that leads nowhere is a mistake, and not a missing file.
    match fs::symlink_metadata(&global) {
        Ok(_) => Ok((global, true)),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok((global, false)),
        Err(error) => Err(error).with_context(|| format!("cannot use {}", global.display())),
    }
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
    use std::os::unix::fs::symlink;

    /// Settings from a file and options, without this process's environment.
    fn configuration(folder: &Path, content: &str, options: &[&str]) -> Configuration {
        let file = folder.join("hotdesk.toml");
        fs::write(&file, content).unwrap();
        let cli = Cli::parse_from([&["hotdesk"], options, &["shell"]].concat());
        let files = Files {
            global: folder.join("missing"),
            has_global: false,
            project: Some(file),
        };
        let home = Path::new("/home/me");
        let mut configuration = Configuration::from_files(&cli, files, home).unwrap();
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
            let read = |name: &str| (name == variable).then(|| "not valid".into());
            let mut add = |options: &[&str]| {
                let cli = Cli::parse_from([&["hotdesk"], options, &["shell"]].concat());
                configuration.add_variables(&cli, &read, folder.path(), folder.path())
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
                configuration.files.project = None;
            }
            configuration.added.clear();
            configuration.add_mounts();
            configuration.added[0].origin.clone().unwrap()
        };
        assert!(origin(true).contains("'a = false' in the project file"));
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
                has_global: true,
                project: Some(project.clone()),
            };
            let mut configuration = Configuration::from_files(&cli, files, Path::new("/home/me"))?;
            configuration.add_mounts();
            Ok::<_, anyhow::Error>(configuration)
        };
        for args in [&["work"] as &[&str], &["--profile", "work", "shell"]] {
            let configuration = load(args).unwrap();
            assert_eq!(configuration.state, Some(folder.path().join("work")));
            assert_eq!(
                configuration.dev_shell.to_string(),
                folder.path().join("b").display().to_string()
            );
            let origin = configuration.added[0].origin.clone().unwrap();
            assert!(
                origin.contains("profile 'work' ('notes = false'"),
                "{origin}"
            );
            let shown = configuration.show(Path::new("/home/me")).unwrap();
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
        assert_eq!((plain.config.cpus.value.get(), &plain.state), (1, &None));
        assert_eq!(plain.config.env.active().count(), 2);
        assert_eq!(plain.left_out, ["ANTHROPIC_API_KEY"]);
        let shown = plain.show(Path::new("/home/me")).unwrap();
        assert!(!shown.contains("a key"), "{shown}");
        assert!(
            shown.contains("# Only with a profile: ANTHROPIC_API_KEY\n"),
            "{shown}"
        );

        let error = |args: &[&str]| load(args).err().unwrap().to_string();
        assert_eq!(
            error(&["claude"]),
            "the profile 'claude' is disabled. Available are: work. Commands are: shell, config, cache, projects"
        );
        assert!(error(&["--profile", "a", "shell"]).ends_with("Available are: work"));
        fs::write(&global, "[profiles.list]\ninherits = \"claude\"").unwrap();
        assert!(error(&["shell"]).contains("cannot be named 'list'"));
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
                    has_global: true,
                    project: None,
                };
                let cli = Cli::parse_from(["hotdesk", profile]);
                let configuration = Configuration::from_files(&cli, files, Path::new("/home/me"));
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
                .value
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
    }

    #[test]
    fn the_settings_are_shown_without_control_characters() {
        let folder = tempfile::tempdir().unwrap();
        let root = folder.path().join("a\n\x1b[2J");
        fs::create_dir(&root).unwrap();
        let options = ["--memory", "3G", "--add-dir", "/b\x07:ro"];
        let shown = configuration(&root, "cpus = 3\n[mounts]\nnotes = \"/c\"", &options)
            .show(Path::new("/home/me"))
            .unwrap();
        assert!(!shown.contains(['\x1b', '\x07']), "{shown:?}");
        for line in [
            "# Global file: none, there is no",
            "# Project file: ",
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

//! Collects the settings of all sources. From here on, nobody has to know where they come from.

use std::{
    env,
    ffi::OsString,
    fmt::{Display, Write},
    fs,
    io::ErrorKind,
    path::{Path, PathBuf},
    str::FromStr,
};

use anyhow::{Context, Result, anyhow, bail};
use hotdesk_config::{Config, Layer, Source, Switch, resolve};
use hotdesk_dev_shell::Choice;
use hotdesk_folders::{Added, Folders, real};
use hotdesk_notice::printable;

use crate::{
    cli::Cli,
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
    files: Files,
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
        let files = Files::find(home)?;
        let mut configuration = Self {
            config: Config::default(),
            dev_shell: Choice::default(),
            added: cli.added(),
            files,
        };
        // From general to specific
        if configuration.files.has_global {
            configuration.add_file(&configuration.files.global.clone(), home)?;
        }
        if let Some(project) = configuration.files.project.clone() {
            configuration.add_file(&project, home)?;
        }
        let current = env::current_dir().context("cannot use the current folder")?;
        configuration.add_variables(cli, &|name| env::var_os(name), &current, home)?;
        configuration.add_options(cli, &current, home);
        configuration.add_mounts();
        Ok(configuration)
    }

    fn add_file(&mut self, path: &Path, home: &Path) -> Result<()> {
        let layer = Layer::read(path, home)?;
        let choice = layer
            .dev_shell
            .as_deref()
            .map(Choice::from_str)
            .transpose()
            .map_err(|error| anyhow!("dev-shell in {} is not usable: {error}", path.display()))?;
        let folder = path.parent().unwrap_or(path);
        self.add(
            layer,
            choice.map(|choice| starting_at(choice, folder, home)),
            &Source::File(path.to_owned()),
        );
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
    }

    /// An option for the same folder wins, and then decides about the access.
    fn add_mounts(&mut self) {
        let options: Vec<_> = self
            .added
            .iter()
            .map(|option| (real(&option.path), option.read_only))
            .collect();
        let global = Source::File(self.files.global.clone());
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
                if setting.source == global {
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
    pub fn show(&self) -> String {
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
        ];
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
        format!("{}\n\n{}", lines.join("\n"), self.config.show())
    }

    /// Fails if a VM could change what the next one gets: one of the files, also if it is still missing, or a
    /// link on the way to a mount. `state` is a folder that the VM can write to besides those of the project.
    pub fn check_out_of_reach(&self, folders: &Folders, state: &Path) -> Result<()> {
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
        Ok(())
    }
}

impl Files {
    fn find(home: &Path) -> Result<Self> {
        let named = |variable| {
            path(variable)?
                .map(|path| existing(variable, path))
                .transpose()
        };
        let project = named(PROJECT)?;
        if let Some(global) = named(GLOBAL)? {
            return Ok(Self {
                global,
                has_global: true,
                project,
            });
        }
        let global = home.join(".config/hotdesk/config.toml");
        // A link that leads nowhere is a mistake, and not a missing file.
        let has_global = match fs::symlink_metadata(&global) {
            Ok(_) => true,
            Err(error) if error.kind() == ErrorKind::NotFound => false,
            Err(error) => {
                return Err(error).with_context(|| format!("cannot use {}", global.display()));
            }
        };
        Ok(Self {
            global,
            has_global,
            project,
        })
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
        let mut configuration = Configuration {
            config: Config::default(),
            dev_shell: Choice::default(),
            added: cli.added(),
            files: Files {
                global: folder.join("missing"),
                has_global: false,
                project: Some(file.clone()),
            },
        };
        configuration
            .add_file(&file, Path::new("/home/me"))
            .unwrap();
        configuration.add_options(&cli, folder, Path::new("/home/me"));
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
                configuration.files.global = folder.path().join("hotdesk.toml");
            }
            configuration.added.clear();
            configuration.add_mounts();
            configuration.added[0].origin.clone().unwrap()
        };
        assert!(origin(true).contains("'a = false' in the project file"));
        assert!(!origin(false).contains("false"));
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
    fn the_settings_are_shown_without_control_characters() {
        let folder = tempfile::tempdir().unwrap();
        let root = folder.path().join("a\n\x1b[2J");
        fs::create_dir(&root).unwrap();
        let options = ["--memory", "3G", "--add-dir", "/b\x07:ro"];
        let shown = configuration(&root, "cpus = 3\n[mounts]\nnotes = \"/c\"", &options).show();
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

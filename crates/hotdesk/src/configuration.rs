//! Collects the settings of all sources. From here on, nobody has to know where they come from.

use std::{
    env,
    fmt::Display,
    fs,
    io::ErrorKind,
    path::{Path, PathBuf},
    str::FromStr,
};

use anyhow::{Context, Result, anyhow, bail};
use hotdesk_config::{Config, Layer, Source};
use hotdesk_dev_shell::Choice;
use hotdesk_folders::Folders;

use crate::{
    cli::Cli,
    settings::{existing, path},
};

const GLOBAL: &str = "HOTDESK_CONFIG";
const PROJECT: &str = "HOTDESK_PROJECT_CONFIG";

const MEMORY: &str = "HOTDESK_MEMORY";
const CPUS: &str = "HOTDESK_CPUS";
const DEV_SHELL: &str = "HOTDESK_DEV_SHELL";

pub struct Configuration {
    pub config: Config,
    /// The same as in `config`, but a relative folder starts at the right place.
    pub dev_shell: Choice,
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
            files,
        };
        // From general to specific
        if configuration.files.has_global {
            configuration.add_file(&configuration.files.global.clone(), home)?;
        }
        if let Some(project) = configuration.files.project.clone() {
            configuration.add_file(&project, home)?;
        }
        configuration.add_variables()?;
        configuration.add_options(cli);
        Ok(configuration)
    }

    fn add_file(&mut self, path: &Path, home: &Path) -> Result<()> {
        let layer = Layer::read(path)?;
        let choice = layer
            .dev_shell
            .as_deref()
            .map(Choice::from_str)
            .transpose()
            .map_err(|error| anyhow!("dev-shell in {} is not usable: {error}", path.display()))?;
        let folder = path.parent().unwrap_or(path);
        self.add(
            layer,
            choice.map(|choice| choice.starting_at(folder, home)),
            &Source::File(path.to_owned()),
        );
        Ok(())
    }

    fn add_variables(&mut self) -> Result<()> {
        let layer = Layer {
            memory: variable(MEMORY)?,
            ..Layer::default()
        };
        self.add(layer, None, &Source::Variable(MEMORY));
        let layer = Layer {
            cpus: variable(CPUS)?,
            ..Layer::default()
        };
        self.add(layer, None, &Source::Variable(CPUS));
        let choice = variable(DEV_SHELL)?;
        self.add(Layer::default(), choice, &Source::Variable(DEV_SHELL));
        Ok(())
    }

    fn add_options(&mut self, cli: &Cli) {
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
        self.add(Layer::default(), choice, &Source::Option("--dev-shell"));
    }

    fn add(&mut self, mut layer: Layer, dev_shell: Option<Choice>, source: &Source) {
        if let Some(choice) = dev_shell {
            layer.dev_shell = Some(choice.to_string());
            self.dev_shell = choice;
        }
        self.config.apply(layer, source);
    }

    /// Fails if a VM could change one of the files, or create one that is missing. They decide what the next VM
    /// gets. `state` is a folder that the VM can write to besides those of the project.
    pub fn check_out_of_reach(&self, folders: &Folders, state: &Path) -> Result<()> {
        let Files {
            global,
            has_global,
            project,
        } = &self.files;
        if !has_global {
            folders.check_out_of_reach(global, state).with_context(|| {
                format!(
                    "there is no configuration in {} yet, and {GLOBAL} does not name another file",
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

/// An empty variable counts as missing, like for paths.
fn variable<T: FromStr<Err: Display>>(name: &str) -> Result<Option<T>> {
    match env::var(name) {
        Ok(text) if !text.is_empty() => text
            .parse()
            .map(Some)
            .map_err(|error| anyhow!("{name} is not usable: {error}")),
        Err(env::VarError::NotUnicode(_)) => bail!("{name} is not usable"),
        _ => Ok(None),
    }
}

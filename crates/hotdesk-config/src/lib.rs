//! hotdesk's settings: what the user has written into files, and which of several sources wins.
//!
//! This only says what the user wants. Whether it is possible is decided by those who use it.

mod binary_cache;
mod built_in;
mod choice;
mod delay;
mod document;
mod entry;
mod entry_error;
mod host_path;
mod instructions;
mod key;
mod layer;
mod memory;
mod profile;
mod query;
mod refresh;
mod show;
mod state;
mod written;

use std::{
    collections::BTreeMap,
    fmt,
    num::{NonZero, NonZeroU32},
    path::PathBuf,
    thread::available_parallelism,
};

pub use crate::{
    binary_cache::BinaryCache,
    built_in::BuiltIn,
    choice::Choice,
    delay::Delay,
    document::Global,
    entry::{Cache, File, Kind, Mount, Port, Switch, Variable},
    entry_error::{EntryError, Section},
    host_path::resolve,
    instructions::Instructions,
    key::Key,
    layer::Layer,
    memory::Memory,
    profile::{Agent, Chosen, Limits, Profiles, State, is_name},
    query::Query,
    refresh::Refresh,
    show::quote,
    state::StateChoice,
    written::Written,
};

/// Where a setting comes from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Source {
    /// hotdesk itself
    Default,
    /// An extension that is on, by the name of its section
    Extension(&'static str),
    File(PathBuf),
    /// In the global file
    Profile {
        name: String,
        file: PathBuf,
    },
    Variable(&'static str),
    Option(&'static str),
}

impl fmt::Display for Source {
    fn fmt(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Self::Default => formatter.write_str("default"),
            Self::Extension(name) => write!(formatter, "the extension [{name}]"),
            Self::File(path) => path.display().fmt(formatter),
            Self::Profile { name, file } => {
                write!(formatter, "{}, profile '{name}'", file.display())
            }
            Self::Variable(name) | Self::Option(name) => formatter.write_str(name),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Setting<T> {
    pub value: T,
    pub source: Source,
}

impl<T> Setting<T> {
    fn default(value: T) -> Self {
        Self {
            value,
            source: Source::Default,
        }
    }

    fn replace(&mut self, value: Option<T>, source: &Source) {
        if let Some(value) = value {
            *self = Self {
                value,
                source: source.clone(),
            };
        }
    }
}

/// Things with a name. Those that are switched off are still listed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entries<T>(pub BTreeMap<String, Setting<Switch<T>>>);

impl<T> Default for Entries<T> {
    fn default() -> Self {
        Self(BTreeMap::new())
    }
}

impl<T> Entries<T> {
    /// Those that are not switched off.
    pub fn active(&self) -> impl Iterator<Item = (&str, &T, &Source)> {
        self.0.iter().filter_map(|(name, setting)| {
            let value = setting.value.0.as_ref()?;
            Some((name.as_str(), value, &setting.source))
        })
    }

    /// Entries with the same name are replaced as a whole.
    fn replace(&mut self, entries: BTreeMap<String, Switch<T>>, source: &Source) {
        self.0.extend(entries.into_iter().map(|(name, value)| {
            let source = source.clone();
            (name, Setting { value, source })
        }));
    }
}

/// The settings that count, each with its source.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Config {
    pub memory: Setting<Memory>,
    pub cpus: Setting<NonZeroU32>,
    /// As the user has written it. Otherwise that of the project.
    pub dev_shell: Setting<Option<String>>,
    pub dev_shell_refresh: Setting<Refresh>,
    pub mounts: Entries<Mount>,
    pub files: Entries<File>,
    /// By the name of the variable, which can contain `*`
    pub env: Entries<Variable>,
    pub caches: Entries<Cache>,
    pub ports: Entries<Port>,
    pub git: Git,
    pub kvm: Kvm,
    pub rosetta: Rosetta,
    pub docker: Docker,
    pub cargo: Cargo,
    pub nix: Nix,
    pub paste: Paste,
    pub editor: Editor,
    pub dialogs: Dialogs,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Git {
    /// Whether the VM gets a copy of the user's global ignore file.
    pub copy_ignore: Setting<bool>,
    /// Whether the VM can read the other worktrees of the project.
    pub other_worktrees: Setting<bool>,
}

/// Whether programs in the VM can run VMs of their own.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Kvm {
    pub enable: Setting<bool>,
    /// Whether it is an error if this is not possible.
    pub require: Setting<bool>,
}

/// Whether programs for `x86_64` run in the VM.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rosetta {
    pub enable: Setting<bool>,
    /// Whether it is an error if this is not possible.
    pub require: Setting<bool>,
}

/// Whether Docker works in the VM.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Docker {
    pub enable: Setting<bool>,
}

/// Whether Rust projects keep their downloads and builds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cargo {
    pub enable: Setting<bool>,
    /// The folder with the build output, relative to the project
    pub target: Setting<String>,
    /// Whether new worktrees start with a copy of it
    pub copy_target: Setting<bool>,
}

impl Cargo {
    /// Where Cargo builds in most projects
    pub const TARGET: &str = "target";
}

/// Whether the user can paste images and files, and which.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Paste {
    pub enable: Setting<bool>,
    /// Folders whose files need no question
    pub allow: Setting<Vec<PathBuf>>,
}

/// Whether programs in the VM can open files in the user's editor on the host.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Editor {
    pub enable: Setting<bool>,
    /// Otherwise that of the host. Never from a file of a project, because the command runs on the host.
    pub command: Setting<Option<String>>,
    /// Commands in the VM that open it, too
    pub replace: Setting<Vec<String>>,
}

/// How hotdesk asks something during a session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Dialogs {
    pub delay: Setting<Delay>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Nix {
    /// Those that Nix uses besides its own
    pub caches: Entries<BinaryCache>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            memory: Setting::default(Memory::DEFAULT),
            cpus: Setting::default(default_cpus()),
            dev_shell: Setting::default(None),
            dev_shell_refresh: Setting::default(Refresh::Auto),
            mounts: Entries::default(),
            files: Entries::default(),
            env: Entries::default(),
            caches: Entries::default(),
            ports: Entries::default(),
            git: Git {
                copy_ignore: Setting::default(true),
                other_worktrees: Setting::default(true),
            },
            kvm: Kvm {
                enable: Setting::default(false),
                require: Setting::default(true),
            },
            rosetta: Rosetta {
                enable: Setting::default(false),
                require: Setting::default(true),
            },
            docker: Docker {
                enable: Setting::default(false),
            },
            cargo: Cargo {
                enable: Setting::default(false),
                target: Setting::default(Cargo::TARGET.to_owned()),
                copy_target: Setting::default(false),
            },
            nix: Nix::default(),
            paste: Paste {
                enable: Setting::default(true),
                allow: Setting::default(Vec::new()),
            },
            editor: Editor {
                enable: Setting::default(true),
                command: Setting::default(None),
                replace: Setting::default(["vi", "vim", "nano"].map(str::to_owned).into()),
            },
            dialogs: Dialogs {
                delay: Setting::default(Delay::DEFAULT),
            },
        }
    }
}

impl Config {
    /// Adds settings that win over all earlier ones.
    pub fn apply(&mut self, layer: Layer, source: &Source) {
        let Layer {
            memory,
            cpus,
            dev_shell,
            dev_shell_refresh,
            mounts,
            files,
            env,
            caches,
            ports,
            git,
            kvm,
            rosetta,
            docker,
            cargo,
            nix,
            paste,
            editor,
            dialogs,
        } = layer;
        self.memory.replace(memory, source);
        self.cpus.replace(cpus, source);
        self.dev_shell.replace(dev_shell.map(Some), source);
        self.dev_shell_refresh.replace(dev_shell_refresh, source);
        self.mounts.replace(mounts, source);
        self.files.replace(files, source);
        self.env.replace(env, source);
        self.caches.replace(caches, source);
        self.ports.replace(ports, source);
        self.git.copy_ignore.replace(git.copy_ignore, source);
        self.git
            .other_worktrees
            .replace(git.other_worktrees, source);
        self.kvm.enable.replace(kvm.enable, source);
        self.kvm.require.replace(kvm.require, source);
        self.rosetta.enable.replace(rosetta.enable, source);
        self.rosetta.require.replace(rosetta.require, source);
        self.docker.enable.replace(docker.enable, source);
        self.cargo.enable.replace(cargo.enable, source);
        self.cargo.target.replace(cargo.target, source);
        self.cargo.copy_target.replace(cargo.copy_target, source);
        self.nix.caches.replace(nix.caches, source);
        self.paste.enable.replace(paste.enable, source);
        self.paste.allow.replace(paste.allow, source);
        self.editor.enable.replace(editor.enable, source);
        self.editor
            .command
            .replace(editor.command.map(Some), source);
        self.editor.replace.replace(editor.replace, source);
        self.dialogs.delay.replace(dialogs.delay, source);
    }
}

/// Small, like the memory. Several VMs can use the same CPUs of the host.
fn default_cpus() -> NonZeroU32 {
    const MAX: NonZeroU32 = NonZeroU32::new(4).unwrap();
    let available = available_parallelism().map_or(1, NonZero::get);
    u32::try_from(available)
        .ok()
        .and_then(NonZeroU32::new)
        .map_or(MAX, |available| available.min(MAX))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn layer(content: &str) -> Layer {
        Layer::parse(content).unwrap()
    }

    #[test]
    fn defaults() {
        let config = Config::default();
        assert_eq!(config.memory.value.mib(), 2048);
        assert!((1..=4).contains(&config.cpus.value.get()));
        assert_eq!(config.dev_shell.value, None);
    }

    #[test]
    fn later_sources_win() {
        let global = Source::File("/global".into());
        let project = Source::File("/project".into());
        let mut config = Config::default();
        config.apply(layer("memory = \"4G\"\ncpus = 3"), &global);
        config.apply(layer("memory = \"8G\"\ndev-shell = \"ci\""), &project);
        config.apply(layer("cpus = 2"), &Source::Variable("CPUS"));
        assert_eq!(
            (config.memory.value.mib(), &config.memory.source),
            (8192, &project)
        );
        assert_eq!(config.cpus.value.get(), 2);
        assert_eq!(config.cpus.source.to_string(), "CPUS");
        assert_eq!(config.dev_shell.value.as_deref(), Some("ci"));

        config.apply(layer("[git]\ncopy-ignore = false"), &global);
        config.apply(layer("[git]\nother-worktrees = false"), &project);
        let git = &config.git;
        assert_eq!(
            (git.copy_ignore.value, &git.copy_ignore.source),
            (false, &global)
        );
        assert_eq!(git.other_worktrees.source, project);

        config.apply(layer("[kvm]\nenable = true"), &global);
        config.apply(layer("[kvm]\nrequire = false"), &project);
        let Kvm { enable, require } = &config.kvm;
        assert_eq!((enable.value, &enable.source), (true, &global));
        assert_eq!((require.value, &require.source), (false, &project));

        config.apply(layer("[rosetta]\nenable = true"), &global);
        config.apply(layer("[rosetta]\nrequire = false"), &project);
        let Rosetta { enable, require } = &config.rosetta;
        assert_eq!((enable.value, &enable.source), (true, &global));
        assert_eq!((require.value, &require.source), (false, &project));

        // A list replaces the other one as a whole.
        config.apply(layer("[paste]\nallow = [\"/a\", \"/b\"]"), &global);
        config.apply(layer("[paste]\nallow = [\"/c\"]"), &project);
        let allow = &config.paste.allow;
        assert_eq!(
            (allow.value.as_slice(), &allow.source),
            (&[PathBuf::from("/c")][..], &project)
        );
        assert!(config.paste.enable.value);
        config.apply(layer("[paste]\nenable = false"), &global);
        config.apply(layer("[paste]"), &project);
        let enable = &config.paste.enable;
        assert_eq!((enable.value, &enable.source), (false, &global));

        assert_eq!(config.dialogs.delay.value, Delay::DEFAULT);
        config.apply(layer("[dialogs]\ndelay = 1"), &global);
        config.apply(layer("[dialogs]"), &project);
        let delay = &config.dialogs.delay;
        assert_eq!(
            (delay.value.to_string().as_str(), &delay.source),
            ("1", &global)
        );
    }

    #[test]
    fn entries_are_added_replaced_as_a_whole_and_switched_off() {
        let global = Source::File("/global".into());
        let project = Source::File("/project".into());
        let mut config = Config::default();
        config.apply(
            layer("[caches]\na = \"a\"\nb = { path = \"b\", type = \"copy\" }\nc = \"c\""),
            &global,
        );
        config.apply(
            layer("[caches]\nb = \"other\"\nc = false\nd = \"d\""),
            &project,
        );
        let active: Vec<_> = config
            .caches
            .active()
            .map(|(name, cache, source)| (name, cache.path.as_str(), source))
            .collect();
        assert_eq!(
            active,
            [
                ("a", "a", &global),
                ("b", "other", &project),
                ("d", "d", &project)
            ]
        );
        assert_eq!(config.caches.0["c"].source, project);
        // A more specific file can also switch something on again.
        config.apply(layer("[caches]\nc = \"c\""), &Source::File("/third".into()));
        assert_eq!(config.caches.active().count(), 4);
    }
}

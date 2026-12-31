//! Every setting, and in which files it can be.
//!
//! The macros write down what follows from the lists below: how a file is read, and that a setting of one source replaces
//! that of an earlier one. What a setting means, its default and how it is shown needs more than a list.

use std::{
    collections::BTreeMap,
    num::{NonZero, NonZeroU32},
    path::{Path, PathBuf},
    thread::available_parallelism,
};

use serde::Deserialize;

use crate::{
    BinaryCache, Cache, Delay, Entries, File, Memory, Mount, Port, Refresh, Setting, Source,
    Variable, host_path::HostPath, instructions::InstructionsText, setting::Part, state::StateText,
};

/// Defines settings twice: as they are after all sources, and as one source has them, where each can be missing. The text
/// after `as` is what a message calls the table that is expected there.
macro_rules! settings {
    (
        $(#[doc = $about:literal])*
        $name:ident, $layer:ident as $expected:literal {
            $(
                $(#[doc = $doc:literal])*
                $(#[serde($($serde:tt)*)])?
                $setting:ident: $type:ty,
            )*
        }
    ) => {
        $(#[doc = $about])*
        #[derive(Debug, Clone, PartialEq, Eq)]
        pub struct $name {
            $(
                $(#[doc = $doc])*
                pub $setting: $type,
            )*
        }

        #[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
        #[serde(default, deny_unknown_fields, rename_all = "kebab-case", expecting = $expected)]
        pub struct $layer {
            $(
                $(#[serde($($serde)*)])?
                pub $setting: <$type as Part>::Layer,
            )*
        }

        impl Part for $name {
            type Layer = $layer;

            fn apply(&mut self, layer: $layer, source: &Source) {
                $(self.$setting.apply(layer.$setting, source);)*
            }
        }
    };
}

/// A table of a file with all settings of a [`Layer`] and some more. Serde can combine two structs by itself, but
/// then it does not say in which line a mistake is.
///
/// Whoever reads the table takes the rest apart by name, so that the compiler finds a new field that nobody uses. The
/// settings cannot have `#[serde(...)]` here. One outside of a section that needs a check has to do it in its type.
macro_rules! table {
    (
        $(#[doc = $about:literal])*
        $name:ident, $rest:ident { $($more:ident: $more_type:ty,)* }
        $_config:ident, $layer:ident as $_expected:literal {
            $(
                $(#[doc = $_doc:literal])*
                $setting:ident: $type:ty,
            )*
        }
    ) => {
        #[derive(Default, Deserialize)]
        #[serde(default, deny_unknown_fields, rename_all = "kebab-case", expecting = "struct Table")]
        pub struct $name {
            $($setting: <$type as Part>::Layer,)*
            $($more: $more_type,)*
        }

        $(#[doc = $about])*
        pub struct $rest {
            $(pub $more: $more_type,)*
        }

        impl $name {
            /// Separates the settings from the rest. Paths of the host become absolute.
            pub fn split(self, folder: &Path, home: &Path) -> ($layer, $rest) {
                let mut layer = $layer {
                    $($setting: self.$setting,)*
                };
                layer.resolve(folder, home);
                (layer, $rest { $($more: self.$more,)* })
            }
        }
    };
}

/// The settings that every file can have, for one of the macros above. Everything here is allowed in the files of a project,
/// unless `Written::read` refuses it.
macro_rules! with_all_settings {
    ($macro:ident! { $($start:tt)* }) => {
        $macro! {
            $($start)*
            Config, Layer as "struct Layer" {
                memory: Setting<Memory>,
                cpus: Setting<NonZeroU32>,
                /// As the user has written it. Otherwise that of the project.
                dev_shell: Option<Setting<String>>,
                dev_shell_refresh: Setting<Refresh>,
                mounts: Entries<Mount>,
                files: Entries<File>,
                /// By the name of the variable, which can contain `*`
                env: Entries<Variable>,
                caches: Entries<Cache>,
                ports: Entries<Port>,
                git: Git,
                kvm: Kvm,
                rosetta: Rosetta,
                docker: Docker,
                cargo: Cargo,
                nix: Nix,
                paste: Paste,
                editor: Editor,
                dialogs: Dialogs,
            }
        }
    };
}

with_all_settings!(settings! {
    /// The settings that count, each with its source.
});

with_all_settings!(table! {
    /// What only the global file can have. Those of projects are read in the same way, to say what is wrong with them.
    FileTable, GlobalOnly {
        profiles: Option<BTreeMap<String, ProfileTable>>,
        project_groups: Option<BTreeMap<String, Vec<HostPath>>>,
        image_updates: Option<bool>,
    }
});

with_all_settings!(table! {
    /// What only a profile can have
    ProfileTable, ProfileOnly {
        inherits: Option<String>,
        enable: Option<bool>,
        state: Option<StateText>,
        global_instructions: Option<InstructionsText>,
        allowed_in: Option<Vec<String>>,
        ask_in: Option<Vec<String>>,
        version: Option<String>,
        package: Option<PathBuf>,
    }
});

settings! {
    /// What the VM gets of the user's settings for Git, and of the project's repository.
    Git, GitLayer as "struct Git" {
        /// Whether the VM gets a copy of the user's global ignore file.
        copy_ignore: Setting<bool>,
        /// Whether the VM can read the other worktrees of the project.
        other_worktrees: Setting<bool>,
    }
}

settings! {
    /// Whether programs in the VM can run VMs of their own.
    Kvm, KvmLayer as "struct Kvm" {
        enable: Setting<bool>,
        /// Whether it is an error if this is not possible.
        require: Setting<bool>,
    }
}

settings! {
    /// Whether programs for `x86_64` run in the VM.
    Rosetta, RosettaLayer as "struct Rosetta" {
        enable: Setting<bool>,
        /// Whether it is an error if this is not possible.
        require: Setting<bool>,
    }
}

settings! {
    /// Whether Docker works in the VM.
    Docker, DockerLayer as "struct Docker" {
        enable: Setting<bool>,
    }
}

settings! {
    /// Whether Rust projects keep their downloads and builds.
    Cargo, CargoLayer as "struct Cargo" {
        enable: Setting<bool>,
        /// The folder with the build output, relative to the project
        #[serde(deserialize_with = "crate::layer::folder_in_project")]
        target: Setting<String>,
        /// Whether new worktrees start with a copy of it
        copy_target: Setting<bool>,
    }
}

impl Cargo {
    /// Where Cargo builds in most projects
    pub const TARGET: &str = "target";
}

settings! {
    /// What Nix uses in the VM.
    Nix, NixLayer as "struct Nix" {
        /// Those that Nix uses besides its own
        caches: Entries<BinaryCache>,
    }
}

settings! {
    /// Whether the user can paste images and files, and which.
    Paste, PasteLayer as "struct Paste" {
        enable: Setting<bool>,
        /// Folders whose files need no question
        #[serde(deserialize_with = "crate::layer::plain_folders")]
        allow: Setting<Vec<PathBuf>>,
    }
}

settings! {
    /// Whether programs in the VM can open files in the user's editor on the host.
    Editor, EditorLayer as "struct Editor" {
        enable: Setting<bool>,
        /// Otherwise that of the host. Never from a file of a project, because the command runs on the host.
        #[serde(deserialize_with = "crate::layer::command")]
        command: Option<Setting<String>>,
        /// Commands in the VM that open it, too
        #[serde(deserialize_with = "crate::layer::command_names")]
        replace: Setting<Vec<String>>,
    }
}

settings! {
    /// How hotdesk asks something during a session.
    Dialogs, DialogsLayer as "struct Dialogs" {
        delay: Setting<Delay>,
    }
}

impl Default for Config {
    fn default() -> Self {
        Self {
            memory: Setting::default(Memory::DEFAULT),
            cpus: Setting::default(default_cpus()),
            dev_shell: None,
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
            nix: Nix {
                caches: Entries::default(),
            },
            paste: Paste {
                enable: Setting::default(true),
                allow: Setting::default(Vec::new()),
            },
            editor: Editor {
                enable: Setting::default(true),
                command: None,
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
        Part::apply(self, layer, source);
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
        assert_eq!(config.dev_shell, None);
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
        assert_eq!(
            config.dev_shell,
            Some(Setting {
                value: "ci".to_owned(),
                source: project.clone()
            })
        );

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

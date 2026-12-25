//! hotdesk's settings: what the user has written into files, and which of several sources wins.
//!
//! This only says what the user wants. Whether it is possible is decided by those who use it.

mod entry;
mod layer;
mod memory;

use std::{
    collections::BTreeMap,
    fmt,
    num::{NonZero, NonZeroU32},
    path::PathBuf,
    thread::available_parallelism,
};

pub use crate::{
    entry::{Cache, Kind, Switch},
    layer::Layer,
    memory::Memory,
};

/// Where a setting comes from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Source {
    /// hotdesk itself
    Default,
    File(PathBuf),
    Variable(&'static str),
    Option(&'static str),
}

impl fmt::Display for Source {
    fn fmt(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Self::Default => formatter.write_str("default"),
            Self::File(path) => path.display().fmt(formatter),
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
    pub caches: Entries<Cache>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            memory: Setting::default(Memory::DEFAULT),
            cpus: Setting::default(default_cpus()),
            dev_shell: Setting::default(None),
            caches: Entries::default(),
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
            caches,
        } = layer;
        self.memory.replace(memory, source);
        self.cpus.replace(cpus, source);
        self.dev_shell.replace(dev_shell.map(Some), source);
        self.caches.replace(caches, source);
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

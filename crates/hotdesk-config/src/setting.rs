//! Values that know where they come from.

use std::{collections::BTreeMap, fmt, path::PathBuf};

use crate::Switch;

/// Where a setting comes from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Source {
    /// hotdesk itself
    Default,
    /// hotdesk itself, because of another setting
    DefaultFor(&'static str),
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
            Self::DefaultFor(setting) => write!(formatter, "default for this {setting}"),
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
    pub(crate) fn default(value: T) -> Self {
        Self {
            value,
            source: Source::Default,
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
}

/// Something that a source can change, in the way that all sources do it
pub trait Part {
    /// What one source says about it
    type Layer;

    /// What the source does not mention stays.
    fn apply(&mut self, layer: Self::Layer, source: &Source);
}

impl<T> Part for Setting<T> {
    type Layer = Option<T>;

    fn apply(&mut self, value: Option<T>, source: &Source) {
        if let Some(value) = value {
            let source = source.clone();
            *self = Self { value, source };
        }
    }
}

/// Without a default. It is missing until a source has it.
impl<T> Part for Option<Setting<T>> {
    type Layer = Option<T>;

    fn apply(&mut self, value: Option<T>, source: &Source) {
        if let Some(value) = value {
            let source = source.clone();
            *self = Some(Setting { value, source });
        }
    }
}

/// Entries with the same name are replaced as a whole.
impl<T> Part for Entries<T> {
    type Layer = BTreeMap<String, Switch<T>>;

    fn apply(&mut self, entries: Self::Layer, source: &Source) {
        self.0.extend(entries.into_iter().map(|(name, value)| {
            let source = source.clone();
            (name, Setting { value, source })
        }));
    }
}

//! What a named entry can be: a short form, a table, or `false`.

use std::{fmt, marker::PhantomData, num::NonZeroU16, path::PathBuf};

use serde::{
    Deserialize, Deserializer,
    de::{DeserializeOwned, Error, MapAccess, Unexpected, Visitor, value::MapAccessDeserializer},
};

use crate::{Key, host_path};

/// Nothing if the user has switched it off.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Switch<T>(pub Option<T>);

/// Something that the user can write in a short and in a long form.
pub trait Entry: Sized {
    const EXPECTED: &str;
    type Table: DeserializeOwned;

    /// All of them fail with a message.
    fn short(text: &str) -> Result<Self, String>;
    /// Nothing if a number is never possible.
    fn number(_number: i64) -> Option<Result<Self, String>> {
        None
    }
    fn long(table: Self::Table) -> Result<Self, String>;
}

impl<'de, T: Entry> Deserialize<'de> for Switch<T> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserializer.deserialize_any(EntryVisitor(PhantomData))
    }
}

/// An untagged enum could do the same, but would not say what is wrong.
struct EntryVisitor<T>(PhantomData<T>);

impl<'de, T: Entry> Visitor<'de> for EntryVisitor<T> {
    type Value = Switch<T>;

    fn expecting(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
        write!(formatter, "{}, or false", T::EXPECTED)
    }

    fn visit_bool<E: Error>(self, value: bool) -> Result<Switch<T>, E> {
        if value {
            return Err(E::custom(
                "only false is possible here, which switches the entry off",
            ));
        }
        Ok(Switch(None))
    }

    fn visit_str<E: Error>(self, text: &str) -> Result<Switch<T>, E> {
        T::short(text).map(Some).map(Switch).map_err(E::custom)
    }

    fn visit_i64<E: Error>(self, number: i64) -> Result<Switch<T>, E> {
        match T::number(number) {
            Some(value) => value.map(Some).map(Switch).map_err(E::custom),
            None => Err(E::invalid_type(Unexpected::Signed(number), &self)),
        }
    }

    fn visit_map<A: MapAccess<'de>>(self, map: A) -> Result<Switch<T>, A::Error> {
        let table = T::Table::deserialize(MapAccessDeserializer::new(map))?;
        T::long(table).map(Some).map(Switch).map_err(Error::custom)
    }
}

/// A folder of the host that the VM sees at the same path.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
pub struct Mount {
    pub path: PathBuf,
    #[serde(default)]
    pub read_only: bool,
}

impl Entry for Mount {
    const EXPECTED: &str = "the path of a folder, a table with a path";
    type Table = Self;

    fn short(text: &str) -> Result<Self, String> {
        Self::long(Self {
            path: text.into(),
            read_only: false,
        })
    }

    fn long(table: Self) -> Result<Self, String> {
        host_path::check(&table.path.to_string_lossy())?;
        Ok(table)
    }
}

/// A file of the host that the VM gets a copy of.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct File {
    pub source: PathBuf,
    /// A place in the VM, as the user has written it. Otherwise it is the same as on the host.
    pub target: Option<String>,
}

impl Entry for File {
    const EXPECTED: &str = "the path of a file, a table with a source";
    type Table = Self;

    fn short(text: &str) -> Result<Self, String> {
        Self::long(Self {
            source: text.into(),
            target: None,
        })
    }

    fn long(table: Self) -> Result<Self, String> {
        host_path::check(&table.source.to_string_lossy())?;
        Ok(table)
    }
}

/// Where an environment variable for the VM gets its value from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Variable {
    Value(String),
    /// A file that contains only the value
    File(PathBuf),
    /// The variable with the same name on the host
    Forward,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VariableTable {
    file: Option<PathBuf>,
    forward: Option<bool>,
}

impl Entry for Variable {
    const EXPECTED: &str = "a text in quotes, { file = \"...\" }, { forward = true }";
    type Table = VariableTable;

    fn short(text: &str) -> Result<Self, String> {
        if text.contains('\0') {
            return Err("a variable cannot contain a zero".to_owned());
        }
        Ok(Self::Value(text.to_owned()))
    }

    fn long(table: VariableTable) -> Result<Self, String> {
        match table {
            VariableTable {
                file: Some(file),
                forward: None,
            } => {
                host_path::check(&file.to_string_lossy())?;
                Ok(Self::File(file))
            }
            VariableTable {
                file: None,
                forward: Some(true),
            } => Ok(Self::Forward),
            VariableTable {
                file: None,
                forward: Some(false),
            } => Err("to switch it off, use false instead of the table".to_owned()),
            _ => Err("either 'file' or 'forward' is needed".to_owned()),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Cache {
    /// A place in the VM, as the user has written it.
    pub path: String,
    #[serde(default, rename = "type")]
    pub kind: Kind,
    #[serde(default)]
    pub key: Key,
    /// Whether it starts with a copy in a new worktree, and not empty. Only an extension can say this, and only with the
    /// key for a single worktree.
    #[serde(skip)]
    pub is_copied: bool,
}

/// What happens to a cache when several sessions use it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Kind {
    /// Each session has its own copy, and the last one is kept.
    #[default]
    Copy,
}

impl Entry for Cache {
    const EXPECTED: &str = "a path, a table with a path";
    type Table = Self;

    fn short(text: &str) -> Result<Self, String> {
        Ok(Self {
            path: text.to_owned(),
            kind: Kind::default(),
            key: Key::default(),
            is_copied: false,
        })
    }

    fn long(table: Self) -> Result<Self, String> {
        Ok(table)
    }
}

/// A port in the VM that is available on the host.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Port {
    pub port: NonZeroU16,
    /// Only for this session, without names in the browser
    #[serde(default)]
    pub exclusive: bool,
}

const PORT_IS_NO_NUMBER: &str = "a port is a number from 1 to 65535, without quotes";

impl Entry for Port {
    const EXPECTED: &str = "the number of a port, a table with a port";
    type Table = Self;

    fn short(_text: &str) -> Result<Self, String> {
        Err(PORT_IS_NO_NUMBER.to_owned())
    }

    fn number(number: i64) -> Option<Result<Self, String>> {
        let port = u16::try_from(number).ok().and_then(NonZeroU16::new);
        let port = port.map(|port| Self {
            port,
            exclusive: false,
        });
        Some(port.ok_or_else(|| PORT_IS_NO_NUMBER.to_owned()))
    }

    fn long(table: Self) -> Result<Self, String> {
        Ok(table)
    }
}

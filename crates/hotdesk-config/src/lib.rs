//! Reads the configuration of a project.
//!
//! This only says what the user has written. Whether it is possible is decided by those who use it.

use std::{collections::BTreeMap, fmt, fs, path::Path};

use anyhow::{Context, Result, ensure};
use serde::{
    Deserialize, Deserializer,
    de::{MapAccess, Visitor, value::MapAccessDeserializer},
};

/// More than anybody writes by hand.
const MAX_SIZE: u64 = 1 << 20;

/// The file for one project.
#[derive(Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Project {
    /// By name
    #[serde(default)]
    pub caches: BTreeMap<String, Cache>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cache {
    /// A place in the VM, as the user has written it.
    pub path: String,
    pub kind: Kind,
}

/// What happens to a cache when several sessions use it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Kind {
    /// Each session has its own copy, and the last one is kept.
    #[default]
    Copy,
}

impl Project {
    pub fn read(path: &Path) -> Result<Self> {
        let read = || {
            let metadata = fs::metadata(path)?;
            // Reading something else could take forever.
            ensure!(metadata.is_file(), "this is not a file");
            ensure!(metadata.len() <= MAX_SIZE, "the file is too large");
            Ok(toml::from_str(&fs::read_to_string(path)?)?)
        };
        read().with_context(|| format!("cannot use the configuration in {}", path.display()))
    }
}

impl<'de> Deserialize<'de> for Cache {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserializer.deserialize_any(CacheVisitor)
    }
}

/// Accepts a path alone or a table. An untagged enum could do the same, but would not say what is wrong.
struct CacheVisitor;

impl<'de> Visitor<'de> for CacheVisitor {
    type Value = Cache;

    fn expecting(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
        formatter.write_str("a path or a table with a path")
    }

    fn visit_str<E>(self, path: &str) -> Result<Cache, E> {
        Ok(Cache {
            path: path.to_owned(),
            kind: Kind::default(),
        })
    }

    fn visit_map<A: MapAccess<'de>>(self, map: A) -> Result<Cache, A::Error> {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Table {
            path: String,
            #[serde(default, rename = "type")]
            kind: Kind,
        }
        let Table { path, kind } = Table::deserialize(MapAccessDeserializer::new(map))?;
        Ok(Cache { path, kind })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(content: &str) -> Result<Project> {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("hotdesk.toml");
        fs::write(&path, content).unwrap();
        Project::read(&path)
    }

    #[test]
    fn caches_have_a_short_and_a_long_form() {
        let project = read(
            r#"
            [caches]
            downloads = "~/.cache/tool"
            build = { path = "target", type = "copy" }
            other = { path = "other" }
            "#,
        )
        .unwrap();
        let caches: Vec<_> = project
            .caches
            .iter()
            .map(|(name, cache)| (name.as_str(), cache.path.as_str(), cache.kind))
            .collect();
        assert_eq!(
            caches,
            [
                ("build", "target", Kind::Copy),
                ("downloads", "~/.cache/tool", Kind::Copy),
                ("other", "other", Kind::Copy),
            ]
        );
        assert_eq!(read("").unwrap(), Project::default());
        assert_eq!(read("[caches]").unwrap(), Project::default());
    }

    #[test]
    fn mistakes_are_explained() {
        for (content, message) in [
            ("memory = \"4G\"", "unknown field `memory`"),
            ("[caches.pool]\nbuild = \"target\"", "unknown field `build`"),
            ("[caches]\na = 1", "expected a path or a table with a path"),
            ("[caches]\na = {}", "missing field `path`"),
            (
                "[caches]\na = { path = \"a\", type = \"pool\" }",
                "unknown variant `pool`, expected `copy`",
            ),
            (
                "[caches]\na = { path = \"a\", size = 1 }",
                "unknown field `size`",
            ),
            ("[caches]\na = \"a\"\na = \"b\"", "duplicate key"),
            ("caches = 1", "invalid type"),
            ("[caches", "TOML parse error"),
        ] {
            let error = format!("{:#}", read(content).unwrap_err());
            assert!(error.contains(message), "{content}: {error}");
            assert!(error.contains("hotdesk.toml"), "{error}");
            // Where it is
            assert!(error.contains("line"), "{error}");
        }
    }

    #[test]
    fn only_files_are_read() {
        let folder = tempfile::tempdir().unwrap();
        assert!(Project::read(folder.path()).is_err());
        assert!(Project::read(&folder.path().join("missing")).is_err());
        assert!(read(&"#".repeat(2 << 20)).is_err());
    }
}

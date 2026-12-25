use std::{collections::BTreeMap, fs, num::NonZeroU32, path::Path};

use anyhow::{Context, Result, ensure};
use serde::Deserialize;

use crate::{Memory, entry::Switch};

/// More than anybody writes by hand.
const MAX_SIZE: u64 = 1 << 20;

/// What one source says. Everything is optional.
#[derive(Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "kebab-case")]
pub struct Layer {
    pub memory: Option<Memory>,
    pub cpus: Option<NonZeroU32>,
    pub dev_shell: Option<String>,
    pub caches: BTreeMap<String, Switch<crate::Cache>>,
    pub git: Git,
}

#[derive(Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "kebab-case")]
pub struct Git {
    pub copy_ignore: Option<bool>,
    pub other_worktrees: Option<bool>,
}

impl Layer {
    pub fn read(path: &Path) -> Result<Self> {
        let read = || {
            let metadata = fs::metadata(path)?;
            // Reading something else could take forever.
            ensure!(metadata.is_file(), "this is not a file");
            ensure!(metadata.len() <= MAX_SIZE, "the file is too large");
            Self::parse(&fs::read_to_string(path)?)
        };
        read().with_context(|| format!("cannot use the configuration in {}", path.display()))
    }

    pub(crate) fn parse(content: &str) -> Result<Self> {
        Ok(toml::from_str(content)?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Kind;

    fn read(content: &str) -> Result<Layer> {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("hotdesk.toml");
        fs::write(&path, content).unwrap();
        Layer::read(&path)
    }

    #[test]
    fn caches_have_a_short_and_a_long_form() {
        let layer = read(
            r#"
            [caches]
            downloads = "~/.cache/tool"
            build = { path = "target", type = "copy" }
            other = { path = "other" }
            off = false
            "#,
        )
        .unwrap();
        let caches: Vec<_> = layer
            .caches
            .iter()
            .map(|(name, Switch(cache))| {
                let cache = cache
                    .as_ref()
                    .map(|cache| (cache.path.as_str(), cache.kind));
                (name.as_str(), cache)
            })
            .collect();
        assert_eq!(
            caches,
            [
                ("build", Some(("target", Kind::Copy))),
                ("downloads", Some(("~/.cache/tool", Kind::Copy))),
                ("off", None),
                ("other", Some(("other", Kind::Copy))),
            ]
        );
        assert_eq!(read("").unwrap(), Layer::default());
        assert_eq!(read("[caches]").unwrap(), Layer::default());
    }

    #[test]
    fn mistakes_are_explained() {
        for (content, message) in [
            ("memori = \"4G\"", "unknown field `memori`"),
            ("dev_shell = \"a\"", "unknown field `dev_shell`"),
            ("memory = 4", "expected an amount in quotes"),
            ("memory = \"4\"", "a number with M or G at the end"),
            ("cpus = 0", "nonzero"),
            ("cpus = -1", "nonzero"),
            ("cpus = \"4\"", "invalid type"),
            ("[caches.pool]\nbuild = \"target\"", "unknown field `build`"),
            (
                "[caches]\na = 1",
                "expected a path, a table with a path, or false",
            ),
            ("[caches]\na = true", "only false is possible"),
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
            ("[git]\nignore = true", "unknown field `ignore`"),
            ("[git]\ncopy-ignore = 1", "expected a boolean"),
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
        assert!(Layer::read(folder.path()).is_err());
        assert!(Layer::read(&folder.path().join("missing")).is_err());
        assert!(read(&"#".repeat(2 << 20)).is_err());
    }
}

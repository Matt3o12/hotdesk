//! The files with settings: one for the user, and one for a project.

use std::{collections::BTreeMap, fs, path::Path};

use anyhow::{Context, Result, ensure};
use serde::de::DeserializeOwned;

use crate::{
    Layer,
    layer::table,
    profile::{ProfileTable, Profiles},
};

/// More than anybody writes by hand.
const MAX_SIZE: u64 = 1 << 20;

table!(Table {
    profiles: Option<BTreeMap<String, ProfileTable>>,
});

/// What the global file says.
#[derive(Debug, Default)]
pub struct Global {
    pub layer: Layer,
    pub profiles: Profiles,
}

impl Global {
    pub fn read(path: &Path, home: &Path) -> Result<Self> {
        read(path, |table: Table, folder| {
            let (layer, profiles) = table.split(folder, home);
            Ok(Self {
                layer,
                profiles: Profiles::new(profiles.unwrap_or_default(), folder, home)?,
            })
        })
    }
}

impl Layer {
    /// Reads the file of a project.
    pub fn read(path: &Path, home: &Path) -> Result<Self> {
        read(path, |table: Table, folder| {
            let (layer, profiles) = table.split(folder, home);
            ensure!(
                profiles.is_none(),
                "profiles are only possible in the global file"
            );
            Ok(layer)
        })
    }
}

/// `finish` gets what is in the file, and the folder that contains it.
fn read<T: DeserializeOwned, R>(
    path: &Path,
    finish: impl FnOnce(T, &Path) -> Result<R>,
) -> Result<R> {
    let read = || {
        let metadata = fs::metadata(path)?;
        // Reading something else could take forever.
        ensure!(metadata.is_file(), "this is not a file");
        ensure!(metadata.len() <= MAX_SIZE, "the file is too large");
        let table = toml::from_str(&fs::read_to_string(path)?)?;
        finish(table, path.parent().unwrap_or(path))
    };
    read().with_context(|| format!("cannot use the configuration in {}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(content: &str) -> (tempfile::TempDir, std::path::PathBuf) {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("hotdesk.toml");
        fs::write(&path, content).unwrap();
        (folder, path)
    }

    fn read(content: &str) -> Result<Layer> {
        let (_folder, path) = write(content);
        Layer::read(&path, Path::new("/home/me"))
    }

    fn read_global(content: &str) -> Result<Global> {
        let (_folder, path) = write(content);
        Global::read(&path, Path::new("/home/me"))
    }

    #[test]
    fn both_files_have_the_same_settings() {
        let content = "cpus = 3\n[git]\ncopy-ignore = false\n[mounts]\na = \"~/a\"";
        let layer = read(content).unwrap();
        assert_eq!(read_global(content).unwrap().layer, layer);
        let mut expected = Layer::parse(content).unwrap();
        expected.resolve(Path::new("/"), Path::new("/home/me"));
        assert_eq!(layer, expected);
    }

    #[test]
    fn some_settings_are_only_for_the_global_file() {
        for content in ["[profiles]", "[profiles.claude]\nmemory = \"4G\""] {
            assert!(read_global(content).is_ok());
            let error = format!("{:#}", read(content).unwrap_err());
            assert!(
                error.contains("only possible in the global file"),
                "{error}"
            );
        }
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
            ("[mounts]\na = \"\"", "the path is empty"),
            ("[mounts]\na = \"~b\"", "only your own home folder"),
            (
                "[mounts]\na = { path = \"/a\", readonly = true }",
                "unknown field `readonly`, expected `path` or `read-only`",
            ),
            (
                "[files]\na = { target = \"~/.a\" }",
                "missing field `source`",
            ),
            ("[env]\nA = 1", "expected a text in quotes"),
            ("[env]\nA = true", "only false is possible"),
            ("[env]\nA = \"\\u0000\"", "cannot contain a zero"),
            ("[env]\nA = {}", "either 'file' or 'forward'"),
            (
                "[env]\nA = { file = \"/a\", forward = true }",
                "either 'file' or 'forward'",
            ),
            ("[env]\nA = { forward = false }", "use false instead"),
            ("[env]\nA = { value = \"a\" }", "unknown field `value`"),
            ("[git]\nignore = true", "unknown field `ignore`"),
            ("[git]\ncopy-ignore = 1", "expected a boolean"),
            ("[kvm]\nhypervisor = \"a\"", "unknown field `hypervisor`"),
            ("[kvm]\nenable = \"yes\"", "expected a boolean"),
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
        assert!(Layer::read(folder.path(), folder.path()).is_err());
        assert!(Layer::read(&folder.path().join("missing"), folder.path()).is_err());
        assert!(read(&"#".repeat(2 << 20)).is_err());
    }
}

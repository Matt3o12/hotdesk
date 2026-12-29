//! The files with settings: one for the user, and one for a project.

use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, anyhow, ensure};
use serde::de::DeserializeOwned;

use crate::{
    Layer,
    host_path::HostPath,
    layer::table,
    profile::{ProfileTable, Profiles, check_name},
};

/// More than anybody writes by hand.
const MAX_SIZE: u64 = 1 << 20;

table!(Table {
    profiles: Option<BTreeMap<String, ProfileTable>>,
    project_groups: Option<BTreeMap<String, Vec<HostPath>>>,
});

/// What the global file says.
#[derive(Debug, Default)]
pub struct Global {
    pub layer: Layer,
    pub profiles: Profiles,
    /// The folders of each project group, as the user has written them
    pub groups: BTreeMap<String, Vec<PathBuf>>,
}

impl Global {
    /// Relative paths start at `folder`, usually the one that contains the file.
    pub fn read(path: &Path, folder: &Path, home: &Path) -> Result<Self> {
        read(path, |table: Table| {
            let (layer, profiles, groups) = table.split(folder, home);
            let mut resolved = BTreeMap::new();
            for (name, folders) in groups.unwrap_or_default() {
                check_name("project group", &name)?;
                let folders = folders.iter().map(|path| path.resolve_plain(folder, home));
                let folders: Result<_, _> = folders.collect();
                let folders = folders
                    .map_err(|error| anyhow!("cannot use the project group '{name}': {error}"))?;
                resolved.insert(name, folders);
            }
            let profiles = Profiles::new(profiles.unwrap_or_default(), folder, home)?;
            profiles.check_groups(|group| resolved.contains_key(group))?;
            Ok(Self {
                layer,
                profiles,
                groups: resolved,
            })
        })
    }
}

impl Layer {
    /// Reads the file of a project.
    pub fn read(path: &Path, home: &Path) -> Result<Self> {
        read(path, |table: Table| {
            let folder = path.parent().unwrap_or(path);
            let (layer, profiles, groups) = table.split(folder, home);
            ensure!(
                profiles.is_none() && groups.is_none(),
                "profiles and project groups are only possible in the global file"
            );
            Ok(layer)
        })
    }
}

/// `finish` gets what is in the file.
fn read<T: DeserializeOwned, R>(path: &Path, finish: impl FnOnce(T) -> Result<R>) -> Result<R> {
    let read = || {
        let metadata = fs::metadata(path)?;
        // Reading something else could take forever.
        ensure!(metadata.is_file(), "this is not a file");
        ensure!(metadata.len() <= MAX_SIZE, "the file is too large");
        let table = toml::from_str(&fs::read_to_string(path)?)?;
        finish(table)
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
        let (folder, path) = write(content);
        Global::read(&path, folder.path(), Path::new("/home/me"))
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
        for content in [
            "[profiles]",
            "[profiles.claude]\nmemory = \"4G\"",
            "[project-groups]",
        ] {
            assert!(read_global(content).is_ok());
            let error = format!("{:#}", read(content).unwrap_err());
            assert!(
                error.contains("only possible in the global file"),
                "{error}"
            );
        }
    }

    #[test]
    fn groups_have_folders() {
        let groups = |content: &str| {
            let global = read_global(&format!("[project-groups]\n{content}"));
            global.map(|global| global.groups)
        };
        let found = groups("work = [\"~/work\", \"/a/./b\"]\nother = []").unwrap();
        let expected = [
            ("other".to_owned(), vec![]),
            (
                "work".to_owned(),
                vec!["/home/me/work".into(), "/a/b".into()],
            ),
        ];
        assert_eq!(found, BTreeMap::from(expected));
        for (content, message) in [
            ("work = \"/a\"", "line 2"),
            ("work = [\"\"]", "the path is empty"),
            (
                "work = [\"~/a/../b\"]",
                "'work': a path here cannot contain '..'",
            ),
            ("work = [\"../b\"]", "cannot contain '..'"),
            (
                "\"a b\" = []",
                "the project group 'a b' has an unusual name",
            ),
        ] {
            let error = format!("{:#}", groups(content).unwrap_err());
            assert!(error.contains(message), "{content}: {error}");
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
            (
                "[caches]\na = { path = \"a\", key = \":wortree\" }",
                "':wortree' cannot be the key of a cache. Possible are ':repo', ':worktree', ':profile', ':global'",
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
            ("[ports]\na = 0", "a number from 1 to 65535"),
            ("[ports]\na = 65536", "a number from 1 to 65535"),
            ("[ports]\na = \"80\"", "without quotes"),
            ("[ports]\na = { host = 1 }", "unknown field `host`"),
            ("[ports]\na = { exclusive = true }", "missing field `port`"),
            ("[ports]\na = { port = 0 }", "nonzero"),
            (
                "[ports]\na = 1.5",
                "expected the number of a port, a table with a port, or false",
            ),
            ("[ports]\na = true", "only false is possible"),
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

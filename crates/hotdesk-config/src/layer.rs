use std::{collections::BTreeMap, fs, num::NonZeroU32, path::Path};

use anyhow::{Context, Result, ensure};
use serde::Deserialize;

use crate::{Cache, File, Memory, Mount, Switch, Variable, host_path};

/// More than anybody writes by hand.
const MAX_SIZE: u64 = 1 << 20;

/// What one source says. Everything is optional.
#[derive(Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "kebab-case")]
pub struct Layer {
    pub memory: Option<Memory>,
    pub cpus: Option<NonZeroU32>,
    pub dev_shell: Option<String>,
    pub mounts: BTreeMap<String, Switch<Mount>>,
    pub files: BTreeMap<String, Switch<File>>,
    pub env: BTreeMap<String, Switch<Variable>>,
    pub caches: BTreeMap<String, Switch<Cache>>,
    pub git: Git,
    pub kvm: Kvm,
}

#[derive(Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "kebab-case")]
pub struct Git {
    pub copy_ignore: Option<bool>,
    pub other_worktrees: Option<bool>,
}

#[derive(Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "kebab-case")]
pub struct Kvm {
    pub enable: Option<bool>,
    pub require: Option<bool>,
}

impl Layer {
    /// Paths of the host become absolute.
    pub fn read(path: &Path, home: &Path) -> Result<Self> {
        let read = || {
            let metadata = fs::metadata(path)?;
            // Reading something else could take forever.
            ensure!(metadata.is_file(), "this is not a file");
            ensure!(metadata.len() <= MAX_SIZE, "the file is too large");
            Self::parse(&fs::read_to_string(path)?)
        };
        let mut layer = read()
            .with_context(|| format!("cannot use the configuration in {}", path.display()))?;
        layer.resolve(path.parent().unwrap_or(path), home);
        Ok(layer)
    }

    fn resolve(&mut self, folder: &Path, home: &Path) {
        for Mount { path, .. } in active(&mut self.mounts) {
            *path = host_path::resolve(path, folder, home);
        }
        for File { source, .. } in active(&mut self.files) {
            *source = host_path::resolve(source, folder, home);
        }
        for variable in active(&mut self.env) {
            if let Variable::File(path) = variable {
                *path = host_path::resolve(path, folder, home);
            }
        }
    }

    /// Paths stay as the user has written them.
    pub fn parse(content: &str) -> Result<Self> {
        Ok(toml::from_str(content)?)
    }
}

fn active<T>(entries: &mut BTreeMap<String, Switch<T>>) -> impl Iterator<Item = &mut T> {
    entries
        .values_mut()
        .filter_map(|Switch(value)| value.as_mut())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Kind;

    fn read(content: &str) -> Result<Layer> {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("hotdesk.toml");
        fs::write(&path, content).unwrap();
        Layer::read(&path, Path::new("/home/me"))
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
    fn mounts_have_a_short_and_a_long_form() {
        let mut layer = Layer::parse(
            r#"
            [mounts]
            long = { path = "../data", read-only = true }
            off = false
            short = "~/notes"
            "#,
        )
        .unwrap();
        layer.resolve(Path::new("/work/config"), Path::new("/home/me"));
        let mount = |path: &str, read_only| {
            let path = path.into();
            Switch(Some(Mount { path, read_only }))
        };
        assert_eq!(
            layer.mounts.into_iter().collect::<Vec<_>>(),
            [
                ("long".to_owned(), mount("/work/data", true)),
                ("off".to_owned(), Switch(None)),
                ("short".to_owned(), mount("/home/me/notes", false)),
            ]
        );
    }

    #[test]
    fn files_have_a_short_and_a_long_form() {
        let mut layer = Layer::parse(
            r#"
            [files]
            npm = { source = "npmrc", target = "~/.npmrc" }
            ripgrep = "~/.config/ripgrep/config"
            "#,
        )
        .unwrap();
        layer.resolve(Path::new("/work"), Path::new("/home/me"));
        let files: Vec<_> = layer
            .files
            .values()
            .flat_map(|Switch(file)| file)
            .map(|file| (file.source.to_str().unwrap(), file.target.as_deref()))
            .collect();
        assert_eq!(
            files,
            [
                ("/work/npmrc", Some("~/.npmrc")),
                ("/home/me/.config/ripgrep/config", None),
            ]
        );
    }

    #[test]
    fn variables_have_three_forms() {
        let mut layer = Layer::parse(
            "[env]\nA = \"1\"\nB = { file = \"b\" }\nC = { forward = true }\nD = false",
        )
        .unwrap();
        layer.resolve(Path::new("/work"), Path::new("/home/me"));
        assert_eq!(
            layer.env.into_values().collect::<Vec<_>>(),
            [
                Switch(Some(Variable::Value("1".to_owned()))),
                Switch(Some(Variable::File("/work/b".into()))),
                Switch(Some(Variable::Forward)),
                Switch(None),
            ]
        );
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

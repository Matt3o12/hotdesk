use std::{
    collections::BTreeMap,
    num::NonZeroU32,
    path::{Component, Path, PathBuf},
};

use anyhow::Result;
use serde::{Deserialize, Deserializer, de::Error};

use crate::{
    BinaryCache, Cache, Delay, File, Memory, Mount, Port, Refresh, Switch, Variable, host_path,
};

/// What one source says. Everything is optional.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "kebab-case")]
pub struct Layer {
    pub memory: Option<Memory>,
    pub cpus: Option<NonZeroU32>,
    pub dev_shell: Option<String>,
    pub dev_shell_refresh: Option<Refresh>,
    pub mounts: BTreeMap<String, Switch<Mount>>,
    pub files: BTreeMap<String, Switch<File>>,
    pub env: BTreeMap<String, Switch<Variable>>,
    pub caches: BTreeMap<String, Switch<Cache>>,
    pub ports: BTreeMap<String, Switch<Port>>,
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

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "kebab-case")]
pub struct Git {
    pub copy_ignore: Option<bool>,
    pub other_worktrees: Option<bool>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "kebab-case")]
pub struct Kvm {
    pub enable: Option<bool>,
    pub require: Option<bool>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "kebab-case")]
pub struct Rosetta {
    pub enable: Option<bool>,
    pub require: Option<bool>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "kebab-case")]
pub struct Docker {
    pub enable: Option<bool>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "kebab-case")]
pub struct Cargo {
    pub enable: Option<bool>,
    #[serde(deserialize_with = "folder_in_project")]
    pub target: Option<String>,
    pub copy_target: Option<bool>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Nix {
    pub caches: BTreeMap<String, Switch<BinaryCache>>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Paste {
    pub enable: Option<bool>,
    #[serde(deserialize_with = "plain_folders")]
    pub allow: Option<Vec<PathBuf>>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Editor {
    pub enable: Option<bool>,
    #[serde(deserialize_with = "command")]
    pub command: Option<String>,
    #[serde(deserialize_with = "command_names")]
    pub replace: Option<Vec<String>>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Dialogs {
    pub delay: Option<Delay>,
}

/// A table of a file with all settings of a [`Layer`] and some more. Serde can combine two structs by itself, but
/// then it does not say in which line a mistake is.
macro_rules! table {
    ($name:ident { $($field:ident: $type:ty,)* }) => {
        #[derive(Default, serde::Deserialize)]
        #[serde(default, deny_unknown_fields, rename_all = "kebab-case")]
        struct $name {
            memory: Option<$crate::Memory>,
            cpus: Option<std::num::NonZeroU32>,
            dev_shell: Option<String>,
            dev_shell_refresh: Option<$crate::Refresh>,
            mounts: std::collections::BTreeMap<String, $crate::Switch<$crate::Mount>>,
            files: std::collections::BTreeMap<String, $crate::Switch<$crate::File>>,
            env: std::collections::BTreeMap<String, $crate::Switch<$crate::Variable>>,
            caches: std::collections::BTreeMap<String, $crate::Switch<$crate::Cache>>,
            ports: std::collections::BTreeMap<String, $crate::Switch<$crate::Port>>,
            git: $crate::layer::Git,
            kvm: $crate::layer::Kvm,
            rosetta: $crate::layer::Rosetta,
            docker: $crate::layer::Docker,
            cargo: $crate::layer::Cargo,
            nix: $crate::layer::Nix,
            paste: $crate::layer::Paste,
            editor: $crate::layer::Editor,
            dialogs: $crate::layer::Dialogs,
            $($field: $type,)*
        }

        impl $name {
            /// Separates the settings from the rest. Paths of the host become absolute.
            fn split(self, folder: &std::path::Path, home: &std::path::Path) -> ($crate::Layer, $($type,)*) {
                let mut layer = $crate::Layer {
                    memory: self.memory,
                    cpus: self.cpus,
                    dev_shell: self.dev_shell,
                    dev_shell_refresh: self.dev_shell_refresh,
                    mounts: self.mounts,
                    files: self.files,
                    env: self.env,
                    caches: self.caches,
                    ports: self.ports,
                    git: self.git,
                    kvm: self.kvm,
                    rosetta: self.rosetta,
                    docker: self.docker,
                    cargo: self.cargo,
                    nix: self.nix,
                    paste: self.paste,
                    editor: self.editor,
                    dialogs: self.dialogs,
                };
                layer.resolve(folder, home);
                (layer, $(self.$field,)*)
            }
        }
    };
}
pub(crate) use table;

impl Layer {
    pub(crate) fn resolve(&mut self, folder: &Path, home: &Path) {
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
        for path in self.paste.allow.iter_mut().flatten() {
            *path = host_path::resolve(path, folder, home);
        }
    }

    /// Paths stay as the user has written them.
    pub fn parse(content: &str) -> Result<Self> {
        Ok(toml::from_str(content)?)
    }
}

fn command<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Option<String>, D::Error> {
    let command = String::deserialize(deserializer)?;
    if command.trim().is_empty() || command.contains('\0') {
        return Err(D::Error::custom("this is no command"));
    }
    Ok(Some(command))
}

/// Each one becomes the name of a file in the VM.
fn command_names<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<Vec<String>>, D::Error> {
    let names = Vec::<String>::deserialize(deserializer)?;
    let is_plain = |name: &String| {
        let is_known = |byte: u8| byte.is_ascii_alphanumeric() || b"._+-".contains(&byte);
        !name.is_empty() && !matches!(name.as_str(), "." | "..") && name.bytes().all(is_known)
    };
    if let Some(name) = names.iter().find(|name| !is_plain(name)) {
        return Err(D::Error::custom(format!(
            "'{name}' is no plain name of a command, such as \"vim\""
        )));
    }
    Ok(Some(names))
}

/// These have to name the same folder as for other programs, which follow links before `..`.
fn plain_folders<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<Vec<PathBuf>>, D::Error> {
    let paths = Vec::<String>::deserialize(deserializer)?;
    let paths = paths.into_iter().map(|path| {
        host_path::check(&path).map_err(D::Error::custom)?;
        let path = PathBuf::from(path);
        if host_path::has_parent(&path) {
            return Err(D::Error::custom(host_path::NO_PARENT));
        }
        Ok(path)
    });
    paths.collect::<Result<_, _>>().map(Some)
}

/// Everything else about it is checked with the cache that is there.
fn folder_in_project<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<String>, D::Error> {
    let path = String::deserialize(deserializer)?;
    let folder = Path::new(&path);
    let is_inside = |part| matches!(part, Component::Normal(_) | Component::CurDir);
    if path.starts_with('~') || folder.file_name().is_none() || !folder.components().all(is_inside)
    {
        return Err(D::Error::custom(
            "this has to be a folder in the project, relative to its root, such as \"backend/target\"",
        ));
    }
    Ok(Some(path))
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

    #[test]
    fn caches_have_a_short_and_a_long_form() {
        let layer = Layer::parse(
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
        assert_eq!(Layer::parse("").unwrap(), Layer::default());
        assert_eq!(Layer::parse("[caches]").unwrap(), Layer::default());
    }

    #[test]
    fn ports_have_a_short_and_a_long_form() {
        let content = "[ports]\na = 3000\nb = { port = 3000 }\noff = false";
        let layer = Layer::parse(content).unwrap();
        let port = 3000.try_into().unwrap();
        let port = Switch(Some(Port { port }));
        let expected = [("a", port.clone()), ("b", port), ("off", Switch(None))];
        let expected = expected.map(|(name, port)| (name.to_owned(), port));
        assert_eq!(layer.ports, expected.into());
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
    fn folders_whose_files_can_be_pasted() {
        let allow = |text: &str| {
            let mut layer = Layer::parse(&format!("[paste]\nallow = {text}"))?;
            layer.resolve(Path::new("/work"), Path::new("/home/me"));
            Ok::<_, anyhow::Error>(layer.paste.allow)
        };
        let folders = allow(r#"["~/Downloads", "/", "a"]"#).unwrap();
        let expected = ["/home/me/Downloads", "/", "/work/a"].map(PathBuf::from);
        assert_eq!(folders, Some(expected.to_vec()));
        assert_eq!(allow("[]").unwrap(), Some(Vec::new()));
        for wrong in ["\"/a\"", "[\"\"]", "[\"~other\"]", "[\"/a/../b\"]", "true"] {
            assert!(allow(wrong).is_err(), "{wrong}");
        }
    }

    #[test]
    fn the_target_folder_of_cargo_is_in_the_project() {
        let target = |text: &str| Ok::<_, anyhow::Error>(Layer::parse(text)?.cargo.target);
        let expected = Some("backend/target".to_owned());
        assert_eq!(
            target("[cargo]\ntarget = \"backend/target\"").unwrap(),
            expected
        );
        for wrong in ["", ".", "~/target", "/target", "../target", "a/../target"] {
            let error = target(&format!("[cargo]\ntarget = \"{wrong}\"")).unwrap_err();
            assert!(error.to_string().contains("in the project"), "{error}");
        }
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
}

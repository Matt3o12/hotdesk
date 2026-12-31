//! What one source says: its paths, and values that need more than their type.

use std::{
    collections::BTreeMap,
    path::{Component, Path, PathBuf},
};

use anyhow::Result;
use serde::{Deserialize, Deserializer, de::Error};

use crate::{File, Layer, Mount, Switch, Variable, host_path};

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

pub fn command<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Option<String>, D::Error> {
    let command = String::deserialize(deserializer)?;
    if command.trim().is_empty() || command.contains('\0') {
        return Err(D::Error::custom("this is no command"));
    }
    Ok(Some(command))
}

/// Each one becomes the name of a file in the VM.
pub fn command_names<'de, D: Deserializer<'de>>(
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
pub fn plain_folders<'de, D: Deserializer<'de>>(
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
pub fn folder_in_project<'de, D: Deserializer<'de>>(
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
    use crate::{Kind, Port};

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

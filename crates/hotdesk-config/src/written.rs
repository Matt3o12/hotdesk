//! What the files of a project say, in the way that the user has written it.
//!
//! The user accepts these settings, so they are compared, stored and shown. No value is changed for that: `"8192M"` is not
//! `"8G"`, and an entry that is switched off is not a missing one. Only paths of the host are made complete, because
//! otherwise nobody would know what they mean.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use hotdesk_notice::in_home;
use serde::{Deserialize, Serialize};
use toml::{Table, Value};

use crate::{
    Choice, Layer, resolve,
    show::{key, quote},
};

/// The settings of one file of a project, or of several together.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Written(Table);

/// The sections that only contain other sections
const OUTER: &[&str] = &["nix"];

impl Written {
    /// Only for content without mistakes. Relative paths start at `folder`.
    pub(crate) fn parse(content: &str, folder: &Path, home: &Path) -> Result<Self> {
        let mut written = Self(toml::from_str(content)?);
        written.change_paths(&|path| resolve(path, folder, home))?;
        written.remove_empty();
        Ok(written)
    }

    /// What this means. Fails if this version of hotdesk does not know a setting.
    pub fn layer(&self) -> Result<Layer> {
        Ok(self.0.clone().try_into()?)
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Adds settings that win over these. Entries with the same name are replaced as a whole.
    pub fn add(&mut self, other: Self) {
        add(&mut self.0, other.0, true);
    }

    /// The same settings for another folder: every path in `from` becomes the same one in `to`. Nothing if a path cannot be
    /// written then.
    pub fn moved(&self, from: &Path, to: &Path) -> Option<Self> {
        let mut moved = self.clone();
        let change = |path: &Path| match path.strip_prefix(from) {
            // Without this, there would be a slash at the end.
            Ok(rest) if rest.as_os_str().is_empty() => to.to_owned(),
            Ok(rest) => to.join(rest),
            Err(_) => path.to_owned(),
        };
        moved.change_paths(&change).ok()?;
        Some(moved)
    }

    /// The settings as in a file and always in the same order, one in each line. Paths of the host start with `~` in the home
    /// folder. Everything that could hide or rearrange text is visible.
    pub fn lines(&self, home: &Path) -> Vec<String> {
        let mut shown = self.clone();
        // A complete path never starts with it otherwise.
        let shorten = |path: &Path| in_home(path, home);
        // Every path was text before, so a part of it is, too.
        let _ = shown.change_paths(&shorten);
        let mut lines = Vec::new();
        let (sections, settings): (Vec<_>, Vec<_>) =
            shown.0.iter().partition(|(_, value)| value.is_table());
        lines.extend(settings.into_iter().map(|(name, value)| line(name, value)));
        for (name, section) in sections {
            let Value::Table(section) = section else {
                continue;
            };
            if OUTER.contains(&name.as_str()) {
                for (inner, section) in section {
                    let section = section.as_table().into_iter().flatten();
                    lines.push(format!("[{}.{}]", key(name), key(inner)));
                    lines.extend(section.map(|(name, value)| line(name, value)));
                }
            } else {
                lines.push(format!("[{}]", key(name)));
                lines.extend(section.iter().map(|(name, value)| line(name, value)));
            }
        }
        lines
    }

    /// Replaces every path of the host. Those in the VM stay. Fails if a new one is no text.
    fn change_paths(&mut self, change: &dyn Fn(&Path) -> PathBuf) -> Result<()> {
        let change_text = |text: &mut String| {
            text.clone_from(&written(&change(Path::new(text)))?);
            Ok::<_, anyhow::Error>(())
        };
        for (name, value) in &mut self.0 {
            // The field of the long form that has a path, and whether the short form is one
            let (field, is_short) = match (name.as_str(), &mut *value) {
                ("mounts", _) => ("path", true),
                ("files", _) => ("source", true),
                ("env", _) => ("file", false),
                ("paste", Value::Table(paste)) => {
                    let folders = paste.get_mut("allow").and_then(Value::as_array_mut);
                    for folder in folders.into_iter().flatten() {
                        if let Value::String(folder) = folder {
                            change_text(folder)?;
                        }
                    }
                    continue;
                }
                ("dev-shell", Value::String(text)) => {
                    let mut choice: Choice = text.parse().map_err(anyhow::Error::msg)?;
                    if let Choice::Named {
                        folder: Some(folder),
                        ..
                    } = &mut choice
                    {
                        *folder = written(&change(folder))?.into();
                    }
                    *text = choice.to_string();
                    continue;
                }
                _ => continue,
            };
            for (_, entry) in value.as_table_mut().into_iter().flatten() {
                match entry {
                    Value::String(path) if is_short => change_text(path)?,
                    Value::Table(entry) => {
                        if let Some(Value::String(path)) = entry.get_mut(field) {
                            change_text(path)?;
                        }
                    }
                    _ => {}
                }
            }
        }
        Ok(())
    }

    /// A section without a setting says nothing.
    fn remove_empty(&mut self) {
        for name in OUTER {
            if let Some(Value::Table(outer)) = self.0.get_mut(*name) {
                outer.retain(|_, section| !is_empty(section));
            }
        }
        self.0.retain(|_, section| !is_empty(section));
    }
}

fn is_empty(section: &Value) -> bool {
    section.as_table().is_some_and(Table::is_empty)
}

fn written(path: &Path) -> Result<String> {
    path.to_str().map(ToOwned::to_owned).with_context(|| {
        format!(
            "the path {} contains characters that a file with settings cannot contain",
            path.display()
        )
    })
}

/// Only sections are combined. If `has_outer` is true, these are the sections of a file.
fn add(settings: &mut Table, others: Table, has_outer: bool) {
    for (name, value) in others {
        let is_outer = has_outer && OUTER.contains(&name.as_str());
        match (settings.get_mut(&name), value) {
            (Some(Value::Table(section)), Value::Table(other)) if is_outer => {
                add(section, other, false);
            }
            (Some(Value::Table(section)), Value::Table(other)) => section.extend(other),
            (_, value) => {
                settings.insert(name, value);
            }
        }
    }
}

fn line(name: &str, value: &Value) -> String {
    format!("{} = {}", key(name), text(value))
}

fn text(value: &Value) -> String {
    match value {
        Value::String(text) => quote(text),
        Value::Integer(number) => number.to_string(),
        // Always with a point, so that it differs from the number above
        Value::Float(number) => format!("{number:?}"),
        Value::Boolean(value) => value.to_string(),
        // No setting has one.
        Value::Datetime(time) => time.to_string(),
        Value::Array(values) => {
            let values: Vec<_> = values.iter().map(text).collect();
            format!("[{}]", values.join(", "))
        }
        Value::Table(table) => {
            let entries: Vec<_> = table
                .iter()
                .map(|(name, value)| line(name, value))
                .collect();
            format!("{{ {} }}", entries.join(", "))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Config, Source};

    /// Every setting that a project can have, some of them in both forms
    const ALL: &str = r#"
        memory = "8192M"
        cpus = 3
        dev-shell = "../shells#ci"
        dev-shell-refresh = "manual"
        [mounts]
        notes = "../notes"
        long = { path = "~/a", read-only = true }
        off = false
        [files]
        a = "a"
        b = { source = "./b", target = "~/.b" }
        [env]
        VALUE = "~/no path"
        FILE = { file = "token" }
        "X_*" = { forward = true }
        [caches]
        build = "target"
        tool = { path = "~/.tool", key = "own", type = "copy" }
        [ports]
        web = 3000
        own = { port = 3001 }
        [git]
        copy-ignore = false
        other-worktrees = false
        [kvm]
        enable = true
        require = false
        [rosetta]
        enable = true
        require = false
        [docker]
        enable = true
        [cargo]
        enable = true
        target = "a/target"
        copy-target = true
        [nix.caches]
        off = false
        [nix.caches.team]
        url = "https://a.example"
        public-keys = ["main:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA="]
        [paste]
        enable = false
        allow = ["~/Downloads", "b"]
        [dialogs]
        delay = 1.0
    "#;

    const FOLDER: &str = "/home/me/shop/main";
    const HOME: &str = "/home/me";

    fn written(content: &str) -> Written {
        Written::parse(content, Path::new(FOLDER), Path::new(HOME)).unwrap()
    }

    fn lines(content: &str) -> Vec<String> {
        written(content).lines(Path::new(HOME))
    }

    /// The settings without their sources
    fn config(layers: Vec<Layer>) -> Config {
        let mut config = Config::default();
        for layer in layers {
            config.apply(layer, &Source::Default);
        }
        config
    }

    /// A new setting needs an example above, because nothing else notices that one of its paths was forgotten. This cannot
    /// find a new section with entries, which is only shown if it has some.
    #[test]
    fn no_setting_is_missing_in_these_tests() {
        let mut config = Config::default();
        config.apply(Layer::parse(ALL).unwrap(), &Source::File("/a".into()));
        let shown = config.show();
        let (_, dialogs) = shown.split_once("[dialogs]").unwrap();
        let (before, _) = shown.split_once("[editor]").unwrap();
        assert!(
            !format!("{before}{dialogs}").contains("# default"),
            "{shown}"
        );
    }

    #[test]
    fn it_means_the_same_as_the_files() {
        let mut layer = Layer::parse(ALL).unwrap();
        layer.resolve(Path::new(FOLDER), Path::new(HOME));
        layer.dev_shell = Some("/home/me/shop/shells#ci".parse().unwrap());
        assert_eq!(written(ALL).layer().unwrap(), layer);

        // Nothing is lost in between, and what is shown has the same meaning.
        let stored = serde_json::to_string(&written(ALL)).unwrap();
        assert_eq!(
            serde_json::from_str::<Written>(&stored).unwrap(),
            written(ALL)
        );
        let shown = lines(ALL).join("\n");
        assert_eq!(written(&shown), written(ALL), "{shown}");
    }

    #[test]
    fn files_are_combined_like_the_settings_themselves() {
        let own = "memory = \"1G\"\n[mounts]\nnotes = false\nother = \"o\"\n[git]\ncopy-ignore = true\n\
                   [nix.caches]\nteam = false\n[paste]\nallow = []\n[ports]\nweb = { port = 1 }";
        for (first, second) in [(ALL, own), (own, ALL), ("", own), (own, ""), (ALL, ALL)] {
            let (first, second) = (written(first), written(second));
            let expected = config(vec![first.layer().unwrap(), second.layer().unwrap()]);
            let mut both = first;
            both.add(second);
            assert_eq!(config(vec![both.layer().unwrap()]), expected);
        }
    }

    #[test]
    fn only_the_settings_count() {
        let first =
            "# comment\ncpus = 1\nmemory = \"8G\"\n[mounts]\na = \"/a\"\nb = false\n[caches]";
        let second = "memory = \"8G\"\ncpus = 1\nmounts = { b = false, a = \"/x/../a\" }";
        assert_eq!(written(first), written(second));
        for (one, other) in [
            ("memory = \"8G\"", "memory = \"8192M\""),
            ("[mounts]\na = \"/a\"", "[mounts]\na = { path = \"/a\" }"),
            ("[mounts]\na = false", ""),
            ("[docker]\nenable = false", ""),
            ("[dialogs]\ndelay = 1", "[dialogs]\ndelay = 1.0"),
            ("[paste]\nallow = []", ""),
        ] {
            assert_ne!(written(one), written(other), "{one}");
            assert_ne!(lines(one), lines(other), "{one}");
        }
        for nothing in ["", "# a", "[mounts]", "[nix.caches]", "[nix]\n[env]"] {
            assert!(written(nothing).is_empty(), "{nothing}");
        }
    }

    #[test]
    fn settings_are_shown_in_a_fixed_order_with_complete_paths() {
        let content = "[mounts]\nz = \"/z\"\na = \"notes\"\nhome = { path = \"~\", read-only = true }\n\
                       [files]\nb = { source = \"~/b\", target = \"~/b\" }\n[nix.caches]\nx = false\n\
                       [env]\nA = \"/home/me/a\"\n";
        assert_eq!(
            lines(&format!("memory = \"1G\"\ncpus = 1\n{content}")),
            [
                "cpus = 1",
                "memory = \"1G\"",
                "[env]",
                "A = \"/home/me/a\"",
                "[files]",
                "b = { source = \"~/b\", target = \"~/b\" }",
                "[mounts]",
                "a = \"~/shop/main/notes\"",
                "home = { path = \"~\", read-only = true }",
                "z = \"/z\"",
                "[nix.caches]",
                "x = false",
            ]
        );
    }

    #[test]
    fn nothing_can_mislead_the_reader() {
        let content = "[mounts]\n\"a\\nb\" = \"/a\\u202eb\"\n\"c\\u200b\" = \"/c\\u001b[2K\"\n\
                       [env]\nA = \"1\\n[mounts]\\nx = 1\"";
        assert_eq!(
            lines(content),
            [
                "[env]",
                "A = \"1\\n[mounts]\\nx = 1\"",
                "[mounts]",
                "\"a\\nb\" = \"/a\\U0000202Eb\"",
                "\"c\\U0000200B\" = \"/c\\U0000001B[2K\"",
            ]
        );
    }

    #[test]
    fn paths_can_move_to_another_worktree() {
        let main = written(
            "dev-shell = \".#ci\"\n[mounts]\na = \"notes\"\nb = \"../notes\"\nc = \"../main2\"",
        );
        let moved = main.moved(Path::new(FOLDER), Path::new("/home/me/shop/tree"));
        assert_eq!(
            moved.unwrap().lines(Path::new(HOME)),
            [
                "dev-shell = \"~/shop/tree#ci\"",
                "[mounts]",
                "a = \"~/shop/tree/notes\"",
                "b = \"~/shop/notes\"",
                "c = \"~/shop/main2\"",
            ]
        );
    }

    #[test]
    fn a_dev_shell_keeps_its_version_and_name() {
        for (text, stored, shown) in [
            ("ci", "ci", "ci"),
            ("#project/repo1", "#project/repo1", "#project/repo1"),
            (
                ".#project/repo1",
                "/home/me/shop/main#project/repo1",
                "~/shop/main#project/repo1",
            ),
            (
                "../shells?ref=v1.2&dir=tools#rust",
                "/home/me/shop/shells?ref=v1.2&dir=tools#rust",
                "~/shop/shells?ref=v1.2&dir=tools#rust",
            ),
            ("?ref=v1.2#rust", "?ref=v1.2#rust", "?ref=v1.2#rust"),
            ("~?dir=a", "/home/me?dir=a", "~?dir=a"),
            // Marks in the name of a folder still belong to it.
            (
                "./what??#a/b",
                "/home/me/shop/main/what??#a/b",
                "~/shop/main/what??#a/b",
            ),
            ("./a#b#", "/home/me/shop/main/a#b#", "~/shop/main/a#b#"),
        ] {
            let settings = written(&format!("dev-shell = \"{text}\""));
            let layer = settings.layer().unwrap();
            assert_eq!(layer.dev_shell.unwrap().to_string(), stored);
            let lines = settings.lines(Path::new(HOME));
            assert_eq!(lines, [format!("dev-shell = \"{shown}\"")]);
            assert_eq!(written(&lines.join("")), settings);
        }
        for (one, other) in [
            (".", ".?ref=main"),
            (".?ref=v1", ".?ref=v2"),
            (".?ref=v1", ".?ref=refs/tags/v1"),
            (".?dir=a", ".?dir=b"),
            (".#a/b", "./a/b"),
        ] {
            let [one, other] = [one, other].map(|text| written(&format!("dev-shell = \"{text}\"")));
            assert_ne!(one, other);
        }
    }

    #[test]
    fn a_dev_shell_can_move_with_its_version() {
        for (text, expected) in [
            (".?ref=v1#a/b", "~/shop/tree?ref=v1#a/b"),
            ("./x?dir=y", "~/shop/tree/x?dir=y"),
            ("../shells?ref=v1", "~/shop/shells?ref=v1"),
            ("?ref=v1", "?ref=v1"),
        ] {
            let main = written(&format!("dev-shell = \"{text}\""));
            let moved = main.moved(Path::new(FOLDER), Path::new("/home/me/shop/tree"));
            assert_eq!(
                moved.unwrap().lines(Path::new(HOME)),
                [format!("dev-shell = \"{expected}\"")]
            );
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_path_that_is_no_text_is_refused() {
        use std::{ffi::OsStr, os::unix::ffi::OsStrExt};
        let folder = Path::new(OsStr::from_bytes(b"/a\xff"));
        let parse = |content| Written::parse(content, folder, Path::new(HOME));
        assert!(parse("[mounts]\na = \"/a\"").is_ok());
        for content in ["[mounts]\na = \"a\"", "dev-shell = \"./a\""] {
            let error = parse(content).unwrap_err().to_string();
            assert!(error.contains("cannot contain"), "{error}");
        }
    }
}

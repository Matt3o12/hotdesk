//! The files with settings that belong to a project. Each is read once, so whatever the user accepts is what counts.

use std::{
    env, fs,
    io::ErrorKind,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result};
use hotdesk_config::{Layer, Source, Written};
use hotdesk_folders::real;

use crate::{projects::root, settings::named};

const PROJECT: &str = "HOTDESK_PROJECT_CONFIG";
const LOCAL: &str = "HOTDESK_LOCAL_CONFIG";

const PROJECT_FILE: &str = "hotdesk.toml";
const LOCAL_FILE: &str = "hotdesk.local.toml";

#[derive(Default)]
pub struct ProjectFiles {
    /// The project's folder, free of links
    pub folder: PathBuf,
    /// From general to specific
    files: Vec<(PathBuf, Written)>,
    /// Whether the file of the user in the project's folder counts, or would if there was one
    has_local: bool,
}

impl ProjectFiles {
    /// Those for the current folder. Fails if one of them has a mistake.
    pub fn read(home: &Path) -> Result<Self> {
        let current = env::current_dir().context("cannot use the current folder")?;
        let folder = root(&real(&current), home).to_owned();
        let (project, local) = (named(PROJECT)?, named(LOCAL)?);
        // Whoever names a file for the project wants to see nothing of those in there.
        let is_usual = project.is_none();
        let has_local = is_usual && local.is_none();
        let usual = |is_used: bool, name| is_used.then(|| usual(&folder, name)).transpose();
        let paths = [
            project.or(usual(is_usual, PROJECT_FILE)?.flatten()),
            local.or(usual(has_local, LOCAL_FILE)?.flatten()),
        ];
        Self::of(folder, paths.into_iter().flatten(), has_local, home)
    }

    pub fn of(
        folder: PathBuf,
        paths: impl IntoIterator<Item = PathBuf>,
        has_local: bool,
        home: &Path,
    ) -> Result<Self> {
        let files = paths.into_iter().map(|path| {
            let written = Written::read(&path, home)?;
            Ok((path, written))
        });
        Ok(Self {
            folder,
            files: files.collect::<Result<_>>()?,
            has_local,
        })
    }

    /// The settings of each file
    pub fn layers(&self) -> Result<Vec<(Source, Layer)>> {
        let layers = self.files.iter();
        layers
            .map(|(path, written)| Ok((Source::File(path.clone()), written.layer()?)))
            .collect()
    }

    /// The settings of all files together
    pub fn written(&self) -> Written {
        let mut all = Written::default();
        for (_, written) in &self.files {
            all.add(written.clone());
        }
        all
    }

    pub fn contains(&self, source: &Source) -> bool {
        matches!(source, Source::File(file) if self.files.iter().any(|(path, _)| path == file))
    }

    /// The names of the files, or their paths if they are somewhere else. Nothing if there are none
    pub fn names(&self, show: impl Fn(&Path) -> String) -> Option<String> {
        let names = self.files.iter().map(|(path, _)| {
            let name = path.strip_prefix(&self.folder).ok();
            let name = name.filter(|name| name.components().count() == 1);
            name.map_or_else(|| show(path), |name| name.display().to_string())
        });
        let names: Vec<_> = names.collect();
        (!names.is_empty()).then(|| names.join(", "))
    }

    /// Which files there are, with their complete paths
    pub fn describe(&self) -> String {
        let paths = self
            .files
            .iter()
            .map(|(path, _)| path.display().to_string());
        let paths: Vec<_> = paths.collect();
        if paths.is_empty() {
            let folder = self.folder.display();
            format!("none, there is no {PROJECT_FILE} or {LOCAL_FILE} in {folder}")
        } else {
            paths.join(", ")
        }
    }

    /// Where the user can switch off a setting without changing the files of others
    pub fn own_file(&self) -> String {
        if self.has_local {
            LOCAL_FILE.to_owned()
        } else {
            format!("the file that {LOCAL} names")
        }
    }
}

/// A file in the project's folder, if there is one. A link that leads nowhere is a mistake, and not a missing file.
fn usual(folder: &Path, name: &str) -> Result<Option<PathBuf>> {
    let path = folder.join(name);
    match fs::symlink_metadata(&path) {
        Ok(_) => Ok(Some(path)),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error).with_context(|| format!("cannot use {}", path.display())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hotdesk_config::Config;

    /// Otherwise, a session could get something else than the user has seen.
    #[test]
    fn the_accepted_settings_are_those_of_the_session() {
        let folder = tempfile::tempdir().unwrap();
        let home = Path::new("/home/me");
        let (shared, own) = (
            folder.path().join(PROJECT_FILE),
            folder.path().join(LOCAL_FILE),
        );
        fs::write(
            &shared,
            r#"
                memory = "8G"
                mounts = { a = { path = "a", read-only = true }, b = "b", c = "c" }
                paste = { allow = ["one"] }
                git = { copy-ignore = false }
                env = { A = { file = "a" }, B = "1" }
                nix.caches.x = { url = "http://a", public-keys = ["a:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA="] }
            "#,
        )
        .unwrap();
        fs::write(
            &own,
            r#"
                cpus = 2
                mounts = { a = { path = "other" }, b = false }
                paste = { allow = ["two"] }
                git = { other-worktrees = false }
                env = { A = "2" }
                nix.caches.x = false
            "#,
        )
        .unwrap();
        let files = ProjectFiles::of(folder.path().to_owned(), [shared, own], true, home).unwrap();
        // All from the same place, because only the values matter here.
        let source = Source::File("/file".into());
        let config = |layers: Vec<Layer>| {
            let mut config = Config::default();
            for layer in layers {
                config.apply(layer, &source);
            }
            config.show()
        };
        let layers = files.layers().unwrap();
        let used = config(layers.into_iter().map(|(_, layer)| layer).collect());
        assert_eq!(used, config(vec![files.written().layer().unwrap()]));
        assert!(used.contains("b = false"), "{used}");
        assert_eq!(
            files.names(|_| String::new()).unwrap(),
            "hotdesk.toml, hotdesk.local.toml"
        );
    }

    #[test]
    fn a_link_that_leads_nowhere_is_not_a_missing_file() {
        let folder = tempfile::tempdir().unwrap();
        assert_eq!(usual(folder.path(), PROJECT_FILE).unwrap(), None);
        let link = folder.path().join(PROJECT_FILE);
        std::os::unix::fs::symlink("missing", &link).unwrap();
        let found = usual(folder.path(), PROJECT_FILE).unwrap();
        assert_eq!(found.as_ref(), Some(&link));
        ProjectFiles::of(folder.path().to_owned(), found, true, Path::new("/"))
            .err()
            .unwrap();
    }
}

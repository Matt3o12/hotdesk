//! Where a cache can appear.

use std::{
    fs,
    path::{Component, Path, PathBuf},
};

use anyhow::{Context, Result, anyhow, bail, ensure};
use hotdesk_rules::{Cache, HOME, Rule, cache_title, cache_way_out};

/// What the places depend on. All paths are free of links, and the same in the VM as on the host.
#[derive(Debug)]
pub struct Places<'a> {
    pub project: &'a Path,
    /// Where the session starts, in the project
    pub current: &'a Path,
    /// Git's data, which can also be in the project
    pub git_dirs: &'a [PathBuf],
}

/// Turns an entry of the configuration into a rule. The key says who shares the cache. `~` is the home folder in the VM, and a
/// relative path starts at the project. [`hotdesk_rules::Plan`] checks whether it fits to the other rules.
///
/// `extension` is the one that adds the cache, if the user has not.
pub fn rule(
    name: &str,
    path: &str,
    key: &str,
    extension: Option<&'static str>,
    places: &Places,
) -> Result<Rule> {
    checked_rule(name, path, key, extension, places, &check_folders)
}

/// The same without looking at the folders of this computer.
pub fn rule_anywhere(
    name: &str,
    path: &str,
    key: &str,
    extension: Option<&'static str>,
    places: &Places,
) -> Result<Rule> {
    checked_rule(name, path, key, extension, places, &|_, _| Ok(()))
}

/// `check` gets the place and the project if one contains the other.
fn checked_rule(
    name: &str,
    path: &str,
    key: &str,
    extension: Option<&'static str>,
    places: &Places,
    check: &dyn Fn(&Path, &Path) -> Result<()>,
) -> Result<Rule> {
    check_name(name)?;
    place(path, places)
        .and_then(|(target, within)| {
            if within == places.project {
                check(&target, &within)?;
            }
            Ok((target, within))
        })
        .map(|(target, within)| {
            Rule::Cache(Cache {
                name: name.to_owned(),
                key: key.to_owned(),
                target,
                within,
                extension,
                file: None,
            })
        })
        .map_err(|error| {
            let title = cache_title(name, extension);
            let way_out = cache_way_out(name, extension);
            anyhow!("{title} cannot be at '{path}': {error:#}{way_out}")
        })
}

/// The name is also that of a folder.
fn check_name(name: &str) -> Result<()> {
    let is_plain = |c: char| c.is_ascii_alphanumeric() || c == '-' || c == '_';
    ensure!(
        !name.is_empty()
            && name.len() <= 64
            && name.chars().all(is_plain)
            && !name.starts_with('-'),
        "'{name}' cannot be the name of a cache. It can have up to 64 letters, digits, hyphens and underscores"
    );
    Ok(())
}

/// The place in the VM, and the folder that it has to be in.
fn place(path: &str, places: &Places) -> Result<(PathBuf, PathBuf)> {
    let home = Path::new(HOME);
    ensure!(!path.is_empty(), "the path is empty");
    ensure!(
        !path.contains(char::is_control),
        "the path contains characters that are not visible"
    );
    let full = match path.strip_prefix('~') {
        Some(rest) if rest.is_empty() || rest.starts_with('/') => {
            home.join(rest.trim_start_matches('/'))
        }
        Some(_) => bail!("only the home folder of the VM's own user is known, as '~'"),
        None => places.project.join(path),
    };
    let mut target = PathBuf::new();
    for part in full.components() {
        match part {
            Component::ParentDir => bail!("the path must not contain '..'"),
            Component::CurDir => {}
            part => target.push(part),
        }
    }

    let within = [places.project, home]
        .into_iter()
        .find(|folder| target.starts_with(folder))
        .context("this is neither in the project nor in the home folder of the VM, which is '~'")?;
    ensure!(
        target != within,
        "this would cover all of {}",
        within.display()
    );
    if within == places.project {
        check_project(&target, places)?;
    }
    Ok((target, within.to_owned()))
}

fn check_project(target: &Path, places: &Places) -> Result<()> {
    let inside = target.strip_prefix(places.project)?;
    let is_git = inside.iter().any(|name| name.eq_ignore_ascii_case(".git"))
        || places
            .git_dirs
            .iter()
            .any(|folder| folder.starts_with(target) || target.starts_with(folder));
    ensure!(!is_git, "Git keeps its data there");
    ensure!(
        !places.current.starts_with(target),
        "hotdesk was started in this folder, which would be covered"
    );
    Ok(())
}

/// Fails if the VM would find something else than a folder at this place of the project.
fn check_folders(target: &Path, project: &Path) -> Result<()> {
    // The VM checks this again, because an agent can change it at any time.
    for folder in target.ancestors().take_while(|path| *path != project) {
        let Ok(metadata) = fs::symlink_metadata(folder) else {
            continue;
        };
        ensure!(!metadata.is_symlink(), "{} is a link", folder.display());
        ensure!(metadata.is_dir(), "{} is not a folder", folder.display());
        // On a host that ignores upper and lower case, this is another folder for the VM.
        if let Ok(real) = fs::canonicalize(folder)
            && real != folder
        {
            bail!("{} is {} in reality", folder.display(), real.display());
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    struct Host {
        _folder: tempfile::TempDir,
        project: PathBuf,
    }

    fn host() -> Host {
        let folder = tempfile::tempdir().unwrap();
        let project = fs::canonicalize(folder.path()).unwrap().join("project");
        fs::create_dir_all(project.join("rust/src")).unwrap();
        fs::create_dir_all(project.join(".bare")).unwrap();
        fs::write(project.join("file"), "").unwrap();
        symlink("rust", project.join("link")).unwrap();
        Host {
            _folder: folder,
            project,
        }
    }

    impl Host {
        fn place(&self, path: &str) -> Result<Cache> {
            let places = Places {
                project: &self.project,
                current: &self.project.join("rust/src"),
                git_dirs: &[self.project.join(".bare")],
            };
            match rule("name", path, ":repo", None, &places)? {
                Rule::Cache(cache) => Ok(cache),
                other => bail!("{other:?}"),
            }
        }
    }

    #[test]
    fn paths_start_at_the_project_or_the_home_folder() {
        let host = host();
        let project = host.project.to_str().unwrap();
        for (path, target, within) in [
            ("target", format!("{project}/target"), project),
            ("./rust//target/", format!("{project}/rust/target"), project),
            (&format!("{project}/a"), format!("{project}/a"), project),
            ("~/.a/b", format!("{HOME}/.a/b"), HOME),
            ("~//.a/./b/", format!("{HOME}/.a/b"), HOME),
            ("/home/agent/.a", format!("{HOME}/.a"), HOME),
        ] {
            let cache = host.place(path).unwrap();
            // Paths are also the same if they are written differently.
            assert_eq!(cache.target.to_str(), Some(target.as_str()), "{path}");
            assert_eq!(cache.within, Path::new(within), "{path}");
        }
    }

    #[test]
    fn unsuitable_paths_are_refused() {
        let host = host();
        let parent = host.project.parent().unwrap().display().to_string();
        for (path, reason) in [
            ("", "empty"),
            ("~", "would cover all of /home/agent"),
            ("~/", "would cover all of /home/agent"),
            (".", "would cover all of"),
            ("~other/a", "only the home folder"),
            ("a/../b", "'..'"),
            ("~/../b", "'..'"),
            ("/var/cache", "neither in the project"),
            (&format!("{parent}/projects"), "neither in the project"),
            (&parent, "neither in the project"),
            ("a\nb", "not visible"),
            (".git", "Git keeps"),
            ("sub/.GIT/objects", "Git keeps"),
            (".bare", "Git keeps"),
            (".bare/objects", "Git keeps"),
            ("rust", "was started in this folder"),
            ("rust/src", "was started in this folder"),
            ("link", "is a link"),
            ("link/target", "is a link"),
            ("file", "is not a folder"),
            ("file/a", "is not a folder"),
        ] {
            let error = format!("{:#}", host.place(path).unwrap_err());
            assert!(error.contains(reason), "{path}: {error}");
            assert!(error.contains("the cache 'name' cannot be at"), "{error}");
        }
        // Only where both names lead to the same folder
        if host.project.join("FILE").exists() {
            fs::create_dir(host.project.join("target")).unwrap();
            let error = format!("{:#}", host.place("Target").unwrap_err());
            assert!(error.contains("in reality"), "{error}");
        }
    }

    #[test]
    fn a_cache_of_an_extension_can_be_switched_off() {
        let host = host();
        let places = Places {
            project: &host.project,
            current: &host.project,
            git_dirs: &[],
        };
        let error = rule("a", "link", ":repo", Some("tool"), &places).unwrap_err();
        let link = host.project.join("link");
        assert_eq!(
            error.to_string(),
            format!(
                "the cache 'a', which the extension [tool] adds, cannot be at 'link': {} is a link. 'a = false' under \
                 [caches] in the project file switches it off",
                link.display()
            )
        );
    }

    #[test]
    fn names_are_simple() {
        for name in ["a", "cargo-registry", "A_1"] {
            check_name(name).unwrap();
        }
        for name in [
            "",
            ".",
            "..",
            "a/b",
            "a b",
            "-a",
            "lost+found",
            "ä",
            &"a".repeat(65),
        ] {
            assert!(check_name(name).is_err(), "{name}");
        }
    }
}

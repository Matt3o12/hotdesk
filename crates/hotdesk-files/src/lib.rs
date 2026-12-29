//! Files of the host that the user wants to have in the VM: where they appear there, and how to read them.

use std::{
    fs::{self, File},
    io::Read,
    os::unix::fs::PermissionsExt,
    path::{Component, Path, PathBuf},
};

use anyhow::{Context, Result, bail, ensure};
use hotdesk_rules::{HOME, Rule};
use rustix::fs::{CWD, Mode, OFlags, openat};

/// Folders of the VM's system. What hotdesk itself relies on is there too, such as the settings of the SSH
/// server.
const SYSTEM: &[&str] = &[
    "/bin", "/boot", "/dev", "/etc", "/lib", "/nix", "/proc", "/root", "/run", "/sbin", "/sys",
    "/tmp", "/usr", "/var",
];

/// The place of a file in the VM. Without a wish, it is the same as on the host, relative to the home folder
/// if it is in there. `source` is absolute.
pub fn place(source: &Path, target: Option<&str>, home: &Path) -> Result<PathBuf> {
    let place = if let Some(target) = target {
        named(target)?
    } else {
        // `~` can stand for the home folder.
        let real_home = home.is_absolute().then(|| fs::canonicalize(home).ok());
        [Some(home), real_home.flatten().as_deref()]
            .into_iter()
            .flatten()
            .find_map(|home| source.strip_prefix(home).ok())
            .map_or_else(|| source.to_owned(), |path| Path::new(HOME).join(path))
    };
    let name = place.display();
    ensure!(
        !Path::new(HOME).starts_with(&place),
        "{name} is a folder in the VM"
    );
    if let Some(system) = SYSTEM.iter().find(|system| place.starts_with(system)) {
        bail!(
            "it cannot be at {name}, because {system} belongs to the system of the VM. Choose another \
             'target'"
        );
    }
    Ok(place)
}

fn named(target: &str) -> Result<PathBuf> {
    ensure!(
        !target.contains(char::is_control),
        "the target contains characters that are not visible"
    );
    let full = match target.strip_prefix("~/") {
        Some(rest) => Path::new(HOME).join(rest.trim_start_matches('/')),
        None if target.starts_with('/') => target.into(),
        None => {
            bail!("the target '{target}' has to start with '/', or with '~/' for the home folder")
        }
    };
    ensure!(
        !target.ends_with('/'),
        "the target '{target}' is a folder. Add the name of the file"
    );
    ensure!(
        !full.components().any(|part| part == Component::ParentDir),
        "the target '{target}' must not contain '..'"
    );
    Ok(full.components().collect())
}

/// Fails if something else already uses this place in the VM, or needs a folder there. Generated files count as
/// well: the VM depends on them, and a user who replaces one by accident would not notice.
pub fn check_place(place: &Path, others: &[Rule]) -> Result<()> {
    for rule in others {
        let (other, what) = match rule {
            Rule::Mount(mount) => (&mount.target, "is a folder of the host"),
            Rule::File(file) | Rule::Cover(file) => (&file.target, "is needed for another file"),
            Rule::Placeholder(path) => (path, "is needed for another file"),
            Rule::Link(link) => (&link.path, "leads to a folder of the host"),
            Rule::Cache(cache) => (&cache.target, "is a cache"),
            Rule::Variable(..) | Rule::Script(_) | Rule::ServiceData(_) | Rule::Finish(_) => {
                continue;
            }
        };
        ensure!(
            !place.starts_with(other) && !other.starts_with(place),
            "it cannot be at {}, because {} {what}",
            place.display(),
            other.display()
        );
    }
    Ok(())
}

/// A file that is open. Nobody can replace it any more.
#[derive(Debug)]
pub struct Opened {
    file: File,
    max: u64,
    pub executable: bool,
}

/// Opens a file for reading. No part of the absolute path may be a link: if somebody has put one there since the
/// path was checked, this fails.
pub fn open(path: &Path, max: u64) -> Result<Opened> {
    let file = open_plain(path)?;
    let metadata = file.metadata()?;
    // Reading something else could take forever.
    ensure!(metadata.is_file(), "this is not a file");
    ensure!(
        metadata.len() <= max,
        "this is too large, {max} bytes are possible"
    );
    Ok(Opened {
        file,
        max,
        executable: metadata.permissions().mode() & 0o111 != 0,
    })
}

/// Opens a file or folder. Fails if any part of the absolute path is a link.
pub fn open_plain(path: &Path) -> Result<File> {
    // Without waiting, in case it is something like a pipe
    let flags = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC;
    let mut opened = openat(CWD, "/", flags | OFlags::DIRECTORY, Mode::empty())?;
    let mut parts = path.components().peekable();
    ensure!(
        parts.next() == Some(Component::RootDir),
        "the path is not absolute"
    );
    while let Some(part) = parts.next() {
        let Component::Normal(name) = part else {
            bail!("the path is not plain");
        };
        let kind = match parts.peek() {
            Some(_) => OFlags::DIRECTORY,
            None => OFlags::empty(),
        };
        opened = openat(&opened, name, flags | kind, Mode::empty())?;
    }
    Ok(File::from(opened))
}

impl Opened {
    pub fn read(self) -> Result<Vec<u8>> {
        let mut content = Vec::new();
        // It can have grown.
        self.file
            .take(self.max + 1)
            .read_to_end(&mut content)
            .context("cannot read it")?;
        ensure!(content.len() as u64 <= self.max, "this is too large");
        Ok(content)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hotdesk_rules::{Access, Cache, File as Copied, Link, Mount};
    use std::os::unix::fs::symlink;

    #[test]
    fn a_file_keeps_its_place() {
        let home = Path::new("/Users/me");
        for (source, target, expected) in [
            ("/Users/me/.config/a", None, "/home/agent/.config/a"),
            ("/opt/a", None, "/opt/a"),
            ("/Users/other/a", None, "/Users/other/a"),
            ("/etc/a", Some("~/.a"), "/home/agent/.a"),
            ("/a", Some("~//.a/./b"), "/home/agent/.a/b"),
            ("/a", Some("/srv/a"), "/srv/a"),
            ("/a", Some("/home/agent/a"), "/home/agent/a"),
        ] {
            let place = place(Path::new(source), target, home).unwrap();
            assert_eq!(place, Path::new(expected));
        }
    }

    #[test]
    fn unsuitable_places_are_refused() {
        let home = Path::new("/Users/me");
        for (source, target, reason) in [
            ("/etc/a", None, "/etc belongs to the system"),
            ("/nix/store/a", None, "/nix belongs to the system"),
            ("/Users/me", None, "is a folder"),
            (
                "/a",
                Some("/etc/hotdesk/sshd_config"),
                "belongs to the system",
            ),
            ("/a", Some("/run/hotdesk/a"), "belongs to the system"),
            ("/a", Some("/home"), "is a folder"),
            ("/a", Some("~"), "has to start with"),
            ("/a", Some("~/"), "is a folder"),
            ("/a", Some("~/.config/"), "is a folder"),
            ("/a", Some("a"), "has to start with"),
            ("/a", Some(""), "has to start with"),
            ("/a", Some("~me/a"), "has to start with"),
            ("/a", Some("~/../../etc/a"), "'..'"),
            ("/a", Some("/a\nb"), "not visible"),
        ] {
            let error = place(Path::new(source), target, home)
                .unwrap_err()
                .to_string();
            assert!(error.contains(reason), "{source} {target:?}: {error}");
        }
    }

    #[test]
    fn nothing_that_exists_is_replaced() {
        let others = [
            Rule::Mount(Mount::same_path(
                Path::new("/p"),
                Access::Optional { together: true },
            )),
            Rule::File(Copied::new("/home/agent/.a/file", "")),
            Rule::Link(Link {
                path: "/home/agent/link".into(),
                destination: "/p".into(),
            }),
            Rule::Cache(Cache {
                name: "a".into(),
                key: ":repo".into(),
                target: "/home/agent/.cache/a".into(),
                within: HOME.into(),
                extension: None,
                file: None,
            }),
            Rule::Placeholder("/tree/.git".into()),
            Rule::Variable("A".into(), "/free".into()),
        ];
        for place in [
            "/p",
            "/p/a",
            "/home/agent/.a",
            "/home/agent/.a/file",
            "/home/agent/.a/file/b",
            "/home/agent/link/a",
            "/home/agent/.cache",
            "/home/agent/.cache/a/b",
            "/tree/.git",
        ] {
            assert!(check_place(Path::new(place), &others).is_err(), "{place}");
        }
        for place in ["/free", "/pp", "/home/agent/.a/other", "/tree/file"] {
            check_place(Path::new(place), &others).unwrap();
        }
    }

    #[test]
    fn only_files_without_links_are_read() {
        let folder = tempfile::tempdir().unwrap();
        let root = fs::canonicalize(folder.path()).unwrap();
        fs::create_dir(root.join("a")).unwrap();
        fs::write(root.join("a/file"), "content").unwrap();
        symlink("a", root.join("folder")).unwrap();
        symlink("a/file", root.join("link")).unwrap();
        let read = |path: &str, max| open(&root.join(path), max)?.read();
        assert_eq!(read("a/file", 7).unwrap(), b"content");
        assert!(!open(&root.join("a/file"), 7).unwrap().executable);
        for (path, max) in [
            ("a/file", 6),
            ("a", 100),
            ("missing", 100),
            ("folder/file", 100),
            ("link", 100),
            ("a/../a/file", 100),
        ] {
            assert!(read(path, max).is_err(), "{path}");
        }
        assert!(open(Path::new("file"), 100).is_err());

        fs::set_permissions(root.join("a/file"), PermissionsExt::from_mode(0o755)).unwrap();
        assert!(open(&root.join("a/file"), 7).unwrap().executable);
        // It must not wait for somebody who writes.
        rustix::fs::mkfifoat(CWD, root.join("pipe"), Mode::RUSR | Mode::WUSR).ok();
        assert!(read("pipe", 100).is_err());
    }
}

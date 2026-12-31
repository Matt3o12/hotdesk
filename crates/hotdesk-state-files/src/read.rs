//! Reads files that an agent could have replaced with something else.

use std::{
    ffi::{OsStr, OsString},
    fs::{File, OpenOptions},
    io::{self, ErrorKind, Read},
    os::{
        fd::OwnedFd,
        unix::{ffi::OsStringExt, fs::OpenOptionsExt},
    },
    path::{Path, PathBuf},
};

use anyhow::{Context, Result};
use hotdesk_files::open_plain;
use rustix::{
    fs::{AtFlags, Mode, OFlags, openat, readlinkat, statat},
    io::Errno,
};

use crate::Copies;

/// Without following a link, and without waiting for the other side of a named pipe
pub(crate) const OPEN: OFlags = OFlags::RDONLY
    .union(OFlags::NOFOLLOW)
    .union(OFlags::NONBLOCK)
    .union(OFlags::CLOEXEC);

pub(crate) fn open(path: &Path) -> io::Result<File> {
    OpenOptions::new()
        .read(true)
        .custom_flags(OPEN.bits().cast_signed())
        .open(path)
}

/// What is at a path in the state
pub enum Content {
    Missing,
    File(Vec<u8>),
    Link,
    TooLarge,
}

/// Reads a file, but does not follow a link. An agent could have created it.
pub fn read(path: &Path, limit: u64) -> Result<Content> {
    let content = match open(path) {
        Ok(file) => content(file, limit),
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(Content::Missing),
        Err(_) if path.is_symlink() => return Ok(Content::Link),
        Err(error) => Err(error),
    };
    content.with_context(|| format!("cannot read {}", path.display()))
}

fn content(file: File, limit: u64) -> io::Result<Content> {
    let metadata = file.metadata()?;
    if !metadata.is_file() {
        // The agent cannot read it either.
        return Ok(Content::Missing);
    }
    if metadata.len() > limit {
        return Ok(Content::TooLarge);
    }
    let mut content = Vec::new();
    file.take(limit).read_to_end(&mut content)?;
    Ok(Content::File(content))
}

/// The same for a file that the user may manage with Nix. If a link itself names a file in the store, this reads that one,
/// and also returns its path. A link that leads to nothing is the same as no file, as for the agent.
///
/// `name` is relative to the folder, which has to be free of links. One on the way counts like one at the end, but is never
/// followed, also not into the store.
pub fn read_managed(
    folder: &Path,
    name: &Path,
    limit: u64,
    copies: &Copies,
) -> Result<(Content, Option<PathBuf>)> {
    let find = || {
        let mut parent = OwnedFd::from(open(folder)?);
        let mut parts = name.iter().peekable();
        while let Some(part) = parts.next() {
            if parts.peek().is_none() {
                return read_entry(&parent, part, limit, copies);
            }
            parent = match openat(&parent, part, OPEN | OFlags::DIRECTORY, Mode::empty()) {
                Ok(folder) => folder,
                Err(_) if readlinkat(&parent, part, Vec::new()).is_ok() => {
                    return Ok((Content::Link, None));
                }
                Err(error) => return Err(error.into()),
            };
        }
        Ok((Content::Missing, None))
    };
    match find() {
        Err(error) if error.kind() == ErrorKind::NotFound => Ok((Content::Missing, None)),
        found => found.with_context(|| format!("cannot read {}", folder.join(name).display())),
    }
}

/// Reads a file of the user, or one in the Nix store that a link leads to. Follows no other link, also not on the way.
/// `name` is relative to the folder, which has to be free of links.
pub fn read_plain(folder: &Path, name: &Path, max: u64, copies: &Copies) -> Option<Vec<u8>> {
    let path = folder.join(name);
    let parent = OwnedFd::from(open_plain(path.parent()?).ok()?);
    match read_entry(&parent, path.file_name()?, max, copies) {
        Ok((Content::File(content), _)) => Some(content),
        _ => None,
    }
}

fn read_entry(
    parent: &OwnedFd,
    entry: &OsStr,
    limit: u64,
    copies: &Copies,
) -> io::Result<(Content, Option<PathBuf>)> {
    if let Ok(destination) = readlinkat(parent, entry, Vec::new()) {
        let destination = PathBuf::from(OsString::from_vec(destination.into_bytes()));
        return Ok(match copies.read(&destination) {
            Some(content) => (Content::File(content), Some(destination)),
            None if statat(parent, entry, AtFlags::empty()).is_err() => (Content::Missing, None),
            None => (Content::Link, None),
        });
    }
    let content = match openat(parent, entry, OPEN, Mode::empty()) {
        Ok(file) => content(File::from(file), limit)?,
        // It was none a moment ago.
        Err(Errno::LOOP) => Content::Link,
        Err(error) => return Err(error.into()),
    };
    Ok((content, None))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Programs;
    use std::{fs, os::unix::fs::symlink};

    fn describe(content: &Content) -> &str {
        match content {
            Content::File(content) => str::from_utf8(content).unwrap(),
            Content::Missing => "missing",
            Content::TooLarge => "too large",
            Content::Link => "a link",
        }
    }

    #[test]
    fn only_a_link_that_names_the_store_is_followed() {
        let folder = tempfile::tempdir().unwrap();
        let root = fs::canonicalize(folder.path()).unwrap();
        let (state, store) = (root.join("state"), root.join("store"));
        for path in [&state, &store.join("a")] {
            fs::create_dir_all(path).unwrap();
        }
        let stored = store.join("a/file");
        fs::write(&stored, "stored").unwrap();
        fs::write(root.join("secret"), "secret").unwrap();
        symlink(root.join("secret"), store.join("a/out")).unwrap();
        fs::write(state.join("plain"), "plain").unwrap();
        fs::write(state.join("large"), "too large").unwrap();
        rustix::fs::mkfifoat(rustix::fs::CWD, state.join("pipe"), 0o600.into()).unwrap();
        for (name, destination) in [
            ("stored", stored.clone()),
            ("secret", root.join("secret")),
            ("out", store.join("a/out")),
            ("detour", store.join("../secret")),
            ("back", store.join("../store/a/file")),
            ("relative", "../store/a/file".into()),
            ("chain", state.join("stored")),
            ("inside", state.join("plain")),
            ("folder", store.join("a")),
            ("broken", root.join("missing")),
            ("gone", store.join("a/missing")),
        ] {
            symlink(destination, state.join(name)).unwrap();
        }

        let programs = Programs::new("");
        let copies = Copies::of(&store, &programs);
        for name in [
            "plain", "large", "pipe", "missing", "stored", "secret", "out", "detour", "back",
            "relative", "chain", "inside", "folder", "broken", "gone",
        ] {
            let (content, path) = read_managed(&state, Path::new(name), 6, &copies).unwrap();
            assert_eq!(path, (name == "stored").then(|| stored.clone()), "{name}");
            let expected = match name {
                "plain" | "stored" => name,
                "large" => "too large",
                "pipe" | "missing" | "broken" | "gone" => "missing",
                _ => "a link",
            };
            assert_eq!(describe(&content), expected, "{name}");
            let expected = ["plain", "stored"].contains(&name).then(|| name.into());
            let found = read_plain(&state, Path::new(name), 6, &copies);
            assert_eq!(found, expected, "{name}");
        }
        // A link on the way counts for this one as well.
        symlink(&state, root.join("other")).unwrap();
        for (name, expected) in [
            ("other/plain", "a link"),
            ("other/missing", "a link"),
            ("missing/plain", "missing"),
            ("state/plain", "plain"),
        ] {
            let (content, path) = read_managed(&root, Path::new(name), 6, &copies).unwrap();
            assert_eq!((describe(&content), path), (expected, None), "{name}");
        }
        assert!(read_managed(&root, Path::new("secret/plain"), 6, &copies).is_err());
        assert_eq!(
            read_plain(&root, Path::new("other/plain"), 6, &copies),
            None
        );
    }
}

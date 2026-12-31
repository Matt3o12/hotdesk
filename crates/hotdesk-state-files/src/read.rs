//! Reads files that an agent could have replaced with something else.

use std::{
    ffi::OsString,
    fs::{self, File, OpenOptions},
    io::{self, ErrorKind, Read},
    os::{
        fd::OwnedFd,
        unix::{ffi::OsStringExt, fs::OpenOptionsExt},
    },
    path::{Path, PathBuf},
};

use anyhow::{Context, Result};
use hotdesk_files::open_plain;
use rustix::fs::{Mode, OFlags, openat, readlinkat};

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
    let file = match open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(Content::Missing),
        Err(_) if path.is_symlink() => return Ok(Content::Link),
        Err(error) => return Err(error).with_context(|| format!("cannot read {}", path.display())),
    };
    let metadata = file.metadata()?;
    if !metadata.is_file() {
        // The agent cannot read it either.
        return Ok(Content::Missing);
    }
    if metadata.len() > limit {
        return Ok(Content::TooLarge);
    }
    let mut content = Vec::new();
    file.take(limit)
        .read_to_end(&mut content)
        .with_context(|| format!("cannot read {}", path.display()))?;
    Ok(Content::File(content))
}

/// The same for a file that the user may manage with Nix. If a link itself names a file in the store, this reads that one,
/// and also returns its path. A link that leads to nothing is the same as no file, as for the agent.
pub fn read_managed(
    path: &Path,
    limit: u64,
    copies: &Copies,
) -> Result<(Content, Option<PathBuf>)> {
    let content = read(path, limit)?;
    if !matches!(content, Content::Link) {
        return Ok((content, None));
    }
    let destination = fs::read_link(path).unwrap_or_default();
    Ok(match copies.read(&destination) {
        Some(content) => (Content::File(content), Some(destination)),
        None if !path.exists() => (Content::Missing, None),
        None => (Content::Link, None),
    })
}

/// Reads a file of the user, or one in the Nix store that a link leads to. Follows no other link, also not on the way.
/// `name` is relative to the folder, which has to be free of links.
pub fn read_plain(folder: &Path, name: &Path, max: u64, copies: &Copies) -> Option<Vec<u8>> {
    let path = folder.join(name);
    let parent = OwnedFd::from(open_plain(path.parent()?).ok()?);
    let entry = path.file_name()?;
    if let Ok(destination) = readlinkat(&parent, entry, Vec::new()) {
        let destination = PathBuf::from(OsString::from_vec(destination.into_bytes()));
        return copies.read(&destination);
    }
    let file = File::from(openat(&parent, entry, OPEN, Mode::empty()).ok()?);
    let metadata = file.metadata().ok()?;
    if !metadata.is_file() || metadata.len() > max {
        return None;
    }
    let mut content = Vec::new();
    file.take(max).read_to_end(&mut content).ok()?;
    Some(content)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Programs;
    use std::os::unix::fs::symlink;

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
            let (content, path) = read_managed(&state.join(name), 6, &copies).unwrap();
            assert_eq!(path, (name == "stored").then(|| stored.clone()), "{name}");
            let found = match &content {
                Content::File(content) => str::from_utf8(content).unwrap(),
                Content::Missing => "missing",
                Content::TooLarge => "too large",
                Content::Link => "a link",
            };
            let expected = match name {
                "plain" | "stored" => name,
                "large" => "too large",
                "pipe" | "missing" | "broken" | "gone" => "missing",
                _ => "a link",
            };
            assert_eq!(found, expected, "{name}");
            let expected = ["plain", "stored"].contains(&name).then(|| name.into());
            let found = read_plain(&state, Path::new(name), 6, &copies);
            assert_eq!(found, expected, "{name}");
        }
        // A link on the way counts for this one as well.
        symlink(&state, root.join("other")).unwrap();
        assert_eq!(
            read_plain(&root, Path::new("other/plain"), 6, &copies),
            None
        );
    }
}

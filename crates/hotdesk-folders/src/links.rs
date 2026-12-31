//! Follows links itself, to know who could change the way to a file or folder.

use std::{
    ffi::{OsStr, OsString},
    fs,
    os::unix::{ffi::OsStrExt, fs::MetadataExt},
    path::{Component, Path, PathBuf},
};

use anyhow::{Result, bail, ensure};
use hotdesk_files::open_plain;

/// Resolves the links. Fails if one of them is in a folder that a VM can write to, or if this cannot be found
/// out. A host that ignores upper and lower case can call the result something else, see [`usual_name`].
pub fn follow_in(path: &Path, writable: &[&Path]) -> Result<PathBuf> {
    let (links, end) = links(path)?;
    for place in links.iter().chain([&real(&end)]) {
        ensure!(
            !is_second_path(place),
            "{} cannot be compared with the folders that an agent can change. Use the usual path instead",
            path.display()
        );
    }
    let is_writable = |link: &Path| writable.iter().any(|folder| link.starts_with(folder));
    if let Some(link) = links.into_iter().find(|link| is_writable(link)) {
        bail!(
            "{} leads through the link {}, which an agent can change, because the VM can write to \
             that folder. Use the real path instead",
            path.display(),
            link.display()
        );
    }
    Ok(end)
}

/// The path that the host itself uses for a path without links. On a host that ignores upper and lower case, only this
/// one can be compared with others. Neither has to exist. A VM can put a link there at any moment, and resolving that
/// one would let it choose the folder. So this fails unless both are the same without that.
pub fn usual_name(path: PathBuf) -> Result<PathBuf> {
    for parent in path.ancestors() {
        // Whatever the reason is, it stays a path without links.
        let Ok(usual) = fs::canonicalize(parent) else {
            continue;
        };
        if usual == parent {
            break;
        }
        let is_same = match (number(parent), number(&usual)) {
            (Ok(number), Ok(other)) => number == other,
            _ => false,
        };
        ensure!(is_same, "{} is changing at the moment", path.display());
        let rest = path.strip_prefix(parent)?;
        return Ok(usual.components().chain(rest.components()).collect());
    }
    Ok(path)
}

/// Stands for a file or folder on this host. Fails if any part of the path is a link.
pub fn number(path: &Path) -> Result<(u64, u64)> {
    let metadata = open_plain(path)?.metadata()?;
    Ok((metadata.dev(), metadata.ino()))
}

/// Whether this is a place where macOS shows every file a second time. Links to it stay as they are when they
/// are resolved, so the same file has two real paths.
pub fn is_second_path(path: &Path) -> bool {
    let is_hidden = |name: &OsStr| name.as_bytes().starts_with(b".");
    // `~` can stand for the home folder.
    path.is_absolute()
        && (path.starts_with("/System/Volumes") || path.iter().nth(1).is_some_and(is_hidden))
}

/// Resolves links in the part of the path that exists.
pub fn real(path: &Path) -> PathBuf {
    let mut missing = Vec::<OsString>::new();
    for parent in path.ancestors() {
        if let Ok(mut real) = fs::canonicalize(parent) {
            real.extend(missing.iter().rev());
            return real;
        }
        missing.extend(parent.file_name().map(ToOwned::to_owned));
    }
    path.to_owned()
}

/// Every link on the way to an absolute path, also those that other links lead to, and where the path leads
/// in the end. Each link is where it really is. Fails for a circle, because that leads nowhere.
pub fn links(path: &Path) -> Result<(Vec<PathBuf>, PathBuf)> {
    // As in the system. More only happen in a circle.
    const MAX: usize = 40;
    let mut links = Vec::new();
    let mut real = PathBuf::new();
    let mut rest = path.to_owned();
    loop {
        let mut parts = rest.components();
        let Some(part) = parts.next() else {
            return Ok((links, real));
        };
        ensure!(
            links.len() <= MAX,
            "{} leads through too many links",
            path.display()
        );
        let after = parts.as_path().to_owned();
        if part == Component::ParentDir {
            real.pop();
        } else {
            // An absolute path replaces the one before.
            real.push(part);
        }
        let link = real.clone();
        rest = match fs::read_link(&link) {
            Ok(destination) => {
                real.pop();
                // A host that ignores upper and lower case could make it look like another folder.
                let folder = fs::canonicalize(&real).unwrap_or_else(|_| real.clone());
                links.push(folder.join(link.file_name().unwrap_or_default()));
                destination.join(after)
            }
            Err(_) => after,
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::writable;
    use hotdesk_rules::{Access, Mount, Rule};
    use std::os::unix::fs::symlink;

    #[test]
    fn links_that_an_agent_can_change_are_refused() {
        let folder = tempfile::tempdir().unwrap();
        let root = fs::canonicalize(folder.path()).unwrap();
        for path in ["project", "read-only", "real/state"] {
            fs::create_dir_all(root.join(path)).unwrap();
        }
        for (link, destination) in [
            ("direct", "real/state"),
            ("read-only/link", "../real/state"),
            ("project/link", "../real/state"),
            ("project/parent", "../real"),
            ("chain", "project/link"),
            ("to-project", "project"),
            ("circle", "circle"),
        ] {
            symlink(destination, root.join(link)).unwrap();
        }
        symlink(root.join("project/link"), root.join("absolute")).unwrap();
        let rules = [
            Rule::Mount(Mount::same_path(&root.join("project"), Access::Writable)),
            Rule::Mount(Mount::same_path(&root.join("read-only"), Access::ReadOnly)),
        ];
        let check = |path: &str| follow_in(&root.join(path), &writable(&rules));
        for path in [
            "real/state",
            "direct",
            "read-only/link",
            "to-project",
            "to-project/state",
            "missing/state",
        ] {
            assert!(check(path).is_ok(), "{path}");
        }
        for path in ["circle", "circle/state"] {
            let error = check(path).unwrap_err().to_string();
            assert!(error.contains("too many links"), "{path}: {error}");
        }
        for path in [
            "project/link",
            "project/parent/state",
            "chain",
            "absolute",
            "to-project/link",
            "real/../project/link",
        ] {
            let error = check(path).unwrap_err().to_string();
            assert!(error.contains("project/"), "{path}: {error}");
        }
    }
}

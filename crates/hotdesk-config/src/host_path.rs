//! Paths of the host, as the user writes them in a file.

use std::path::{Component, Path, PathBuf};

use serde::Deserialize;

/// A path in a file that is checked while the file is read.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(try_from = "String")]
pub struct HostPath(PathBuf);

impl HostPath {
    pub fn resolve(&self, folder: &Path, home: &Path) -> PathBuf {
        resolve(&self.0, folder, home)
    }

    /// The same for a path that has to name the same folder as for other programs. They follow links before `..`,
    /// so it is refused.
    pub fn resolve_plain(&self, folder: &Path, home: &Path) -> Result<PathBuf, &'static str> {
        if has_parent(&full(&self.0, folder, home)) {
            return Err(NO_PARENT);
        }
        Ok(self.resolve(folder, home))
    }
}

pub const NO_PARENT: &str = "a path here cannot contain '..'";

pub fn has_parent(path: &Path) -> bool {
    path.components().any(|part| part == Component::ParentDir)
}

fn full(path: &Path, folder: &Path, home: &Path) -> PathBuf {
    match path.strip_prefix("~") {
        Ok(rest) => home.join(rest),
        Err(_) => folder.join(path),
    }
}

impl TryFrom<String> for HostPath {
    type Error = String;

    fn try_from(text: String) -> Result<Self, String> {
        check(&text)?;
        Ok(Self(text.into()))
    }
}

/// Finds mistakes while it is still known where they are in the file.
pub fn check(text: &str) -> Result<(), String> {
    if text.is_empty() {
        return Err("the path is empty".to_owned());
    }
    if text.contains('\0') {
        return Err("a path cannot contain a zero".to_owned());
    }
    if text.starts_with('~') && text != "~" && !text.starts_with("~/") {
        return Err("only your own home folder is known, as '~'".to_owned());
    }
    Ok(())
}

/// Makes a path absolute. A relative one starts at `folder`: that of the file that contains it, or where the
/// user is. What `..` leaves
/// is removed, because the path is shown to the user and also decides about a place in the VM.
pub fn resolve(path: &Path, folder: &Path, home: &Path) -> PathBuf {
    let mut plain = PathBuf::new();
    for part in full(path, folder, home).components() {
        match part {
            Component::ParentDir => {
                plain.pop();
            }
            Component::CurDir => {}
            part => plain.push(part),
        }
    }
    plain
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_start_at_the_file_or_the_home_folder() {
        for (path, expected) in [
            ("a", "/etc/hotdesk/a"),
            ("./a/", "/etc/hotdesk/a"),
            ("../a", "/etc/a"),
            ("../../../../a", "/a"),
            ("/a/b", "/a/b"),
            ("~", "/home/me"),
            ("~/a/../b", "/home/me/b"),
            ("a/~", "/etc/hotdesk/a/~"),
        ] {
            check(path).unwrap();
            let path = resolve(
                Path::new(path),
                Path::new("/etc/hotdesk"),
                Path::new("/home/me"),
            );
            assert_eq!(path, Path::new(expected));
        }
        for wrong in ["", "~other/a", "~a", "a\0b"] {
            assert!(check(wrong).is_err(), "{wrong}");
        }
    }
}

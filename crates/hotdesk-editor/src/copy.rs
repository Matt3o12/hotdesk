//! The copy of a file, which the user edits instead.

use std::{
    ffi::OsStr,
    fs::{self, DirBuilder, OpenOptions, Permissions},
    io::{ErrorKind, Result, Write},
    os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt},
    path::{Path, PathBuf},
};

use hotdesk_safe_name::safe;
use tempfile::{Builder, TempDir};

/// It is deleted when this is dropped.
#[derive(Debug)]
pub struct Copy {
    pub file: PathBuf,
    /// The editor starts here. Some read their configuration from the folder in which they start.
    pub empty: PathBuf,
    folder: TempDir,
}

impl Copy {
    /// Somewhere in the folder. A file without content is not created. Without a name, it gets a harmless one that is like
    /// that of the original.
    pub fn new(
        folder: &Path,
        original: &Path,
        name: Option<&str>,
        content: Option<&[u8]>,
    ) -> Result<Self> {
        let mut private = DirBuilder::new();
        private.mode(0o700);
        private.recursive(true).create(folder)?;
        let folder = Builder::new()
            .prefix("")
            .permissions(Permissions::from_mode(0o700))
            .tempdir_in(folder)?;
        let empty = folder.path().join("empty");
        let place = folder.path().join("file");
        private.create(&empty)?;
        private.create(&place)?;
        let name = name.map_or_else(|| like(original.file_name()), str::to_owned);
        let file = place.join(name);
        if let Some(content) = content {
            let mut options = OpenOptions::new();
            options.write(true).create_new(true).mode(0o600);
            options.open(&file)?.write_all(content)?;
        }
        Ok(Self {
            file,
            empty,
            folder,
        })
    }

    /// None if there is no file
    pub fn read(&self) -> Result<Option<Vec<u8>>> {
        match fs::read(&self.file) {
            Ok(content) => Ok(Some(content)),
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error),
        }
    }

    /// Never deletes it.
    pub fn keep(self) -> PathBuf {
        let _ = self.folder.keep();
        self.file
    }
}

/// Editors recognise some files by a dot at the start. But Git, which many of them start, reads `.git` as a reference to a
/// repository, whose configuration can contain commands.
fn like(name: Option<&OsStr>) -> String {
    let name = name.unwrap_or_default().to_string_lossy();
    let safe = safe(&name);
    if name.starts_with('.') && !safe.eq_ignore_ascii_case("git") {
        format!(".{safe}")
    } else {
        safe
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names() {
        for (name, expected) in [
            ("test.c", "test.c"),
            ("COMMIT_EDITMSG", "COMMIT_EDITMSG"),
            (".bashrc", ".bashrc"),
            ("..x", ".x"),
            (".git", "git"),
            (".Git", "git"),
            ("..git", "git"),
            (".g\u{200b}it", ".g_it"),
            ("-u", "u"),
            ("+q", "_q"),
            ("a b;$(c).md", "a_b___c_.md"),
        ] {
            let name = like(Some(name.as_ref()));
            assert_eq!(name.replace("Git", "git"), expected);
        }
        assert_eq!(like(None), "file");
    }

    #[test]
    fn only_the_user_can_read_a_copy() {
        let folder = tempfile::tempdir().unwrap();
        let folder = folder.path().join("new");
        let copy = Copy::new(&folder, Path::new("/a/b.sh"), None, Some(b"text")).unwrap();
        let mode = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
        assert_eq!(copy.file.file_name().unwrap(), "b.sh");
        assert_eq!(mode(&copy.file), 0o600);
        for path in [&folder, copy.folder.path(), &copy.empty] {
            assert_eq!(mode(path), 0o700);
        }
        assert_eq!(copy.read().unwrap().unwrap(), b"text");
        drop(copy);
        assert_eq!(folder.read_dir().unwrap().count(), 0);
    }
}

//! Writes files into the file system of a new disk.
//!
//! The host cannot mount the file systems of Linux everywhere, and its own ones may ignore upper and lower case. So the
//! files never have to exist on the host in this form: they reach `mke2fs` as an archive through a pipe.

use std::{
    ffi::OsString,
    fs::{self, File},
    io::{self, BufWriter, ErrorKind, Read, Write},
    os::unix::{
        ffi::{OsStrExt, OsStringExt},
        fs::{OpenOptionsExt, PermissionsExt},
    },
    path::Path,
    process::{ChildStdin, Command, Stdio},
};

use anyhow::{Context, Result, ensure};
use tar::{Builder, EntryType, Header};

/// The blocks of the file system. Each file needs whole ones.
const BLOCK: u64 = 4096;

/// For the file system itself
const SPARE: u64 = 64 << 20;

/// Nix adds this and a number to names on file systems that ignore upper and lower case.
const CASE_HACK: &[u8] = b"~nix~case~hack~";

/// How much there will be. More does not fit on the disk.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Size {
    pub entries: u64,
    bytes: u64,
}

impl Size {
    pub fn add_file(&mut self, bytes: u64) {
        self.entries += 1;
        self.bytes += bytes.div_ceil(BLOCK) * BLOCK;
    }

    /// Adds a file, or a folder with everything in it.
    pub fn add_tree(&mut self, path: &Path) -> Result<()> {
        let metadata = fs::symlink_metadata(path).with_context(|| cannot_read(path))?;
        if metadata.is_dir() {
            self.add_file(BLOCK);
            for entry in fs::read_dir(path).with_context(|| cannot_read(path))? {
                self.add_tree(&entry?.path())?;
            }
        } else {
            self.add_file(metadata.len());
        }
        Ok(())
    }

    fn disk(self) -> u64 {
        let size = self.bytes + self.bytes / 20 + self.entries * 512 + SPARE;
        size.next_multiple_of(1 << 20)
    }
}

/// The files of a new disk. All of them belong to root, and nobody else can change them. A folder has to come before what is in it.
pub struct Archive<'a> {
    builder: Builder<BufWriter<ChildStdin>>,
    stopped: &'a dyn Fn() -> bool,
}

impl Archive<'_> {
    pub fn folder(&mut self, path: impl AsRef<Path>) -> Result<()> {
        let mut header = header(EntryType::Directory, 0o555, 0);
        self.builder.append_data(&mut header, path, io::empty())?;
        Ok(())
    }

    /// Fails if `content` does not have exactly this length.
    pub fn file(
        &mut self,
        path: impl AsRef<Path>,
        executable: bool,
        length: u64,
        content: impl Read,
    ) -> Result<()> {
        let mode = if executable { 0o555 } else { 0o444 };
        let mut header = header(EntryType::Regular, mode, length);
        let content = Exactly {
            content,
            left: length,
            stopped: self.stopped,
        };
        self.builder.append_data(&mut header, path, content)?;
        Ok(())
    }

    /// Copies a file of the host, or a folder with everything in it.
    pub fn tree(&mut self, source: &Path, path: &Path) -> Result<()> {
        let metadata = fs::symlink_metadata(source).with_context(|| cannot_read(source))?;
        if metadata.is_dir() {
            self.folder(path)?;
            let entries = fs::read_dir(source).with_context(|| cannot_read(source))?;
            let names = entries.map(|entry| Ok(entry?.file_name()));
            let mut names = names.collect::<io::Result<Vec<_>>>()?;
            names.sort();
            for name in names {
                self.tree(&source.join(&name), &path.join(original(name)))?;
            }
        } else if metadata.is_symlink() {
            let destination = fs::read_link(source).with_context(|| cannot_read(source))?;
            let mut header = header(EntryType::Symlink, 0o777, 0);
            self.builder.append_link(&mut header, path, destination)?;
        } else {
            ensure!(
                metadata.is_file(),
                "{} is not a regular file",
                source.display()
            );
            let content = File::open(source).with_context(|| cannot_read(source))?;
            let executable = metadata.permissions().mode() & 0o111 != 0;
            self.file(path, executable, metadata.len(), content)
                .with_context(|| cannot_read(source))?;
        }
        Ok(())
    }
}

fn cannot_read(path: &Path) -> String {
    format!("cannot copy {}", path.display())
}

/// The same each time, whoever does this
fn header(kind: EntryType, mode: u32, length: u64) -> Header {
    let mut header = Header::new_gnu();
    header.set_entry_type(kind);
    header.set_mode(mode);
    header.set_uid(0);
    header.set_gid(0);
    header.set_mtime(1);
    header.set_size(length);
    header
}

/// The name that Nix had to change on this file system
fn original(name: OsString) -> OsString {
    if !cfg!(target_os = "macos") {
        return name;
    }
    let bytes = name.as_bytes();
    let mut places = bytes.windows(CASE_HACK.len());
    match places.position(|part| part == CASE_HACK) {
        Some(place) => OsString::from_vec(bytes.iter().take(place).copied().collect()),
        None => name,
    }
}

/// Without this, an archive could end in the middle of a file and still look complete.
struct Exactly<'a, R> {
    content: R,
    left: u64,
    stopped: &'a dyn Fn() -> bool,
}

impl<R: Read> Read for Exactly<'_, R> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        if (self.stopped)() {
            // Another kind would only repeat it.
            return Err(io::Error::other("interrupted"));
        }
        let length = self.content.read(buffer)?;
        let too_long = || io::Error::new(ErrorKind::InvalidData, "there is more than expected");
        self.left = self.left.checked_sub(length as u64).ok_or_else(too_long)?;
        if length == 0 && !buffer.is_empty() && self.left > 0 {
            return Err(ErrorKind::UnexpectedEof.into());
        }
        Ok(length)
    }
}

/// Creates a disk with these files at `target`. Only the user can read it. If this fails, the disk is not complete,
/// and may still exist.
pub fn create_disk(
    target: &Path,
    size: Size,
    mke2fs: &Path,
    stopped: &dyn Fn() -> bool,
    write: impl FnOnce(&mut Archive) -> Result<()>,
) -> Result<()> {
    let create = || -> Result<()> {
        File::options()
            .create_new(true)
            .write(true)
            .mode(0o600)
            .open(target)?
            .set_len(size.disk())?;
        let mut child = Command::new(mke2fs)
            // The user may have a configuration of their own.
            .env_remove("MKE2FS_CONFIG")
            .args(["-q", "-F", "-t", "ext4", "-m", "0"])
            .args(["-O", "^has_journal,^resize_inode"])
            // Some more for what the file system creates itself
            .args(["-N", &(size.entries + 64).to_string()])
            .args(["-E", "lazy_itable_init=1,nodiscard,root_owner=0:0"])
            .args(["-d", "-"])
            .arg(target)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .with_context(|| format!("cannot run {}", mke2fs.display()))?;
        let input = child.stdin.take().context("mke2fs has no input")?;
        let mut archive = Archive {
            builder: Builder::new(BufWriter::with_capacity(1 << 20, input)),
            stopped,
        };
        let written = write(&mut archive).and_then(|()| {
            let mut input = archive.builder.into_inner()?;
            input.flush()?;
            Ok(())
        });
        let is_refused = |error: &anyhow::Error| {
            let error = error.downcast_ref::<io::Error>();
            error.is_some_and(|error| error.kind() == ErrorKind::BrokenPipe)
        };
        if let Err(error) = written
            && !is_refused(&error)
        {
            let _ = child.kill();
            let _ = child.wait();
            return Err(error);
        }
        let output = child.wait_with_output()?;
        ensure!(
            output.status.success(),
            "mke2fs failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        );
        // After a power failure, there must not be a finished disk with half the content.
        File::open(target)?.sync_all()?;
        Ok(())
    };
    create().with_context(|| format!("cannot create {}", target.display()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    fn never() -> bool {
        false
    }

    /// What is in the file system, with the tool that belongs to it
    fn debugfs(disk: &Path, command: &str) -> String {
        let output = Command::new("debugfs")
            .args(["-R", command])
            .arg(disk)
            .output()
            .unwrap();
        String::from_utf8_lossy(&output.stdout).into_owned()
    }

    #[test]
    fn files_arrive_as_they_are() {
        let folder = tempfile::tempdir().unwrap();
        let source = folder.path().join("source");
        fs::create_dir_all(source.join("bin")).unwrap();
        fs::write(source.join("bin/tool"), "tool").unwrap();
        fs::set_permissions(source.join("bin/tool"), PermissionsExt::from_mode(0o555)).unwrap();
        fs::write(source.join("text"), vec![b'x'; 100_000]).unwrap();
        symlink("/nix/store/other", source.join("link")).unwrap();
        // Longer than the classic format of these archives allows
        let long = "n".repeat(150);
        fs::write(source.join(&long), "").unwrap();

        let mut size = Size::default();
        size.add_file(3);
        size.add_tree(&source).unwrap();
        assert_eq!(size.entries, 7);
        let disk = folder.path().join("disk");
        create_disk(&disk, size, Path::new("mke2fs"), &never, |archive| {
            archive.file("first", false, 3, &b"one"[..])?;
            archive.tree(&source, Path::new("a"))
        })
        .unwrap();
        assert_eq!(debugfs(&disk, "cat /first"), "one");
        assert_eq!(debugfs(&disk, "cat /a/bin/tool"), "tool");
        assert_eq!(debugfs(&disk, "cat /a/text").len(), 100_000);
        assert!(debugfs(&disk, "ls /a").contains(&long));
        assert!(debugfs(&disk, "stat /a/link").contains("/nix/store/other"));
        let tool = debugfs(&disk, "stat /a/bin/tool");
        assert!(tool.contains("Mode:  0555"), "{tool}");
        assert!(tool.contains("User:     0   Group:     0"), "{tool}");
    }

    #[test]
    fn half_a_file_is_no_file() {
        let folder = tempfile::tempdir().unwrap();
        let mut size = Size::default();
        size.add_file(4);
        for (name, content) in [("short", "one"), ("long", "three")] {
            let disk = folder.path().join(name);
            let result = create_disk(&disk, size, Path::new("mke2fs"), &never, |archive| {
                archive.file("a", false, 4, content.as_bytes())
            });
            assert!(result.is_err(), "{name}");
        }
        let disk = folder.path().join("stopped");
        let result = create_disk(&disk, size, Path::new("mke2fs"), &|| true, |archive| {
            archive.file("a", false, 4, &b"four"[..])
        });
        assert!(format!("{:#}", result.unwrap_err()).contains("interrupted"));
    }

    #[test]
    fn a_disk_that_is_too_small_is_an_error() {
        let folder = tempfile::tempdir().unwrap();
        let disk = folder.path().join("disk");
        let length = 200 << 20;
        let result = create_disk(&disk, Size::default(), Path::new("mke2fs"), &never, |a| {
            a.file("a", false, length, io::repeat(1).take(length))
        });
        let error = format!("{:#}", result.unwrap_err());
        assert!(error.contains("mke2fs failed"), "{error}");
    }

    #[test]
    #[cfg(target_os = "macos")]
    fn names_that_nix_has_changed_are_changed_back() {
        for (name, expected) in [("a~nix~case~hack~1", "a"), ("a~nix", "a~nix"), ("A", "A")] {
            assert_eq!(original(name.into()), expected);
        }
    }
}

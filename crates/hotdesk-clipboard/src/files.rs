//! Reads a file that the user has copied, and nothing else.

use std::{
    fs::File,
    io::{self, Read, Seek, Write},
    path::{Path, PathBuf},
};

use rustix::{
    fs::{Mode, OFlags, open},
    io::Errno,
};

use crate::image::START;

pub struct Source {
    file: File,
    pub size: u64,
    /// Of the open file, whatever happens to its name later. It contains no links.
    pub path: String,
}

impl Source {
    /// The path has to come from [`real`]. Does not read anything yet. The error belongs after the name of the file.
    pub fn open(path: &Path) -> Result<Self, String> {
        // An agent can replace a file or a folder of the project with a link, and would get something else then.
        #[cfg(target_os = "macos")]
        let no_links = OFlags::from_bits_retain(NOFOLLOW_ANY);
        #[cfg(not(target_os = "macos"))]
        let no_links = OFlags::NOFOLLOW;
        // Something like a named pipe would block otherwise.
        let flags = OFlags::RDONLY | OFlags::NONBLOCK | OFlags::CLOEXEC | no_links;
        let file = match open(path, flags, Mode::empty()) {
            Ok(file) => File::from(file),
            Err(Errno::LOOP) => {
                return Err("is behind a link, and only real files can be pasted".to_owned());
            }
            Err(error) => return Err(unreadable(&error.into())),
        };
        let metadata = file.metadata().map_err(|error| unreadable(&error))?;
        if metadata.is_dir() {
            return Err("is a folder, and only files can be pasted".to_owned());
        }
        if !metadata.is_file() {
            return Err("is not a file".to_owned());
        }
        let path = open_path(&file, path).map_err(|error| unreadable(&error))?;
        Ok(Self {
            path,
            file,
            size: metadata.len(),
        })
    }

    /// Up to [`START`] bytes, which are also part of the copy. The error belongs after the name of the file.
    pub fn start(&mut self) -> Result<Vec<u8>, String> {
        let mut start = Vec::new();
        (&self.file)
            .take(START as u64)
            .read_to_end(&mut start)
            .and_then(|_| self.file.rewind())
            .map_err(|error| unreadable(&error))?;
        Ok(start)
    }

    /// Returns the number of bytes, which is never more than the size.
    pub fn copy(&mut self, target: &mut impl Write) -> io::Result<u64> {
        io::copy(&mut (&self.file).take(self.size), target)
    }
}

/// `O_NOFOLLOW_ANY`: also for the folders on the way
#[cfg(target_os = "macos")]
const NOFOLLOW_ANY: u32 = 0x2000_0000;

#[cfg(target_os = "macos")]
fn open_path(file: &File, _: &Path) -> io::Result<String> {
    let path = rustix::fs::getpath(file)?;
    // File systems of macOS do not allow other names.
    path.into_string().map_err(io::Error::other)
}

#[cfg(not(target_os = "macos"))]
fn open_path(_: &File, path: &Path) -> io::Result<String> {
    Ok(path.canonicalize()?.to_string_lossy().into_owned())
}

/// These folders are links on every Mac, and programs keep files there that a user can copy.
pub fn real(path: &Path) -> PathBuf {
    let is_link = ["/tmp", "/var", "/etc"]
        .iter()
        .any(|folder| path.starts_with(folder));
    match path.strip_prefix("/") {
        Ok(rest) if cfg!(target_os = "macos") && is_link => Path::new("/private").join(rest),
        _ => path.to_owned(),
    }
}

fn unreadable(error: &io::Error) -> String {
    format!("cannot be read: {}", error.kind())
}

//! Folders whose content an agent may change at any time. No link in them is ever followed: each step on
//! a path starts from the folder before it, which is already open.

use std::{
    ffi::{OsStr, OsString},
    fs::File,
    io::{self, ErrorKind, Read},
    os::{
        fd::{AsFd, BorrowedFd, OwnedFd},
        unix::ffi::OsStringExt,
    },
    path::{Component, Path},
};

use rustix::{
    fs::{
        AtFlags, CWD, Dir, FileType, Mode, OFlags, mkdirat, openat, readlinkat, statat, symlinkat,
    },
    io::Errno,
};

const FOLDER: OFlags = OFlags::RDONLY
    .union(OFlags::DIRECTORY)
    .union(OFlags::NOFOLLOW)
    .union(OFlags::CLOEXEC);

pub enum Item {
    File(File),
    Link(Vec<u8>),
    Folder,
}

/// Finds things below a folder. It is quick if the paths are in their order, because the way to the last
/// one stays open.
pub struct Tree {
    root: OwnedFd,
    /// The way to the last path
    open: Vec<(OsString, OwnedFd)>,
    /// Create folders that are missing.
    create: bool,
}

impl Tree {
    /// Opens a folder for reading. No part of the absolute path may be a link.
    pub fn open(folder: &Path) -> io::Result<Self> {
        let mut root = openat(CWD, "/", FOLDER, Mode::empty())?;
        for part in folder.components() {
            match part {
                Component::RootDir => {}
                Component::Normal(name) => root = openat(&root, name, FOLDER, Mode::empty())?,
                _ => return Err(ErrorKind::InvalidInput.into()),
            }
        }
        Ok(Self {
            root,
            open: Vec::new(),
            create: false,
        })
    }

    /// The same for a folder that things are written to.
    pub fn create_in(folder: &Path) -> io::Result<Self> {
        Ok(Self {
            create: true,
            ..Self::open(folder)?
        })
    }

    /// Nothing if it does not exist, or if something on the way is no folder.
    fn folder(&mut self, path: &Path) -> io::Result<Option<BorrowedFd<'_>>> {
        let mut parts = path.components().peekable();
        let mut known = 0;
        while let (Some((name, _)), Some(part)) = (self.open.get(known), parts.peek())
            && *part == Component::Normal(name)
        {
            known += 1;
            parts.next();
        }
        self.open.truncate(known);
        for part in parts {
            let Component::Normal(name) = part else {
                return Ok(None);
            };
            let parent = self.last();
            if self.create {
                match mkdirat(parent, name, Mode::RWXU) {
                    // openat tells whether it is a folder.
                    Ok(()) | Err(Errno::EXIST) => {}
                    Err(error) => return Err(error.into()),
                }
            }
            match missing(openat(parent, name, FOLDER, Mode::empty()))? {
                Some(folder) => self.open.push((name.to_owned(), folder)),
                None => return Ok(None),
            }
        }
        Ok(Some(self.last()))
    }

    fn last(&self) -> BorrowedFd<'_> {
        self.open
            .last()
            .map_or(self.root.as_fd(), |(_, folder)| folder.as_fd())
    }

    /// Nothing if it does not exist, is not reached without a link, or is something unusual.
    pub fn item(&mut self, path: &Path) -> io::Result<Option<Item>> {
        let Some((parent, name)) = self.parent(path)? else {
            return Ok(None);
        };
        let Some(stat) = missing(statat(parent, name, AtFlags::SYMLINK_NOFOLLOW))? else {
            return Ok(None);
        };
        Ok(match FileType::from_raw_mode(stat.st_mode) {
            FileType::Directory => Some(Item::Folder),
            FileType::Symlink => missing(readlinkat(parent, name, Vec::new()))?
                .map(|target| Item::Link(target.into_bytes())),
            FileType::RegularFile => {
                // Without waiting, in case it is something else by now
                let flags = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC;
                match missing(openat(parent, name, flags, Mode::empty()))?.map(File::from) {
                    Some(file) if file.metadata()?.is_file() => Some(Item::File(file)),
                    _ => None,
                }
            }
            _ => None,
        })
    }

    /// Whether there is something that [`Tree::item`] would return. Does not open it.
    pub fn has(&mut self, path: &Path) -> io::Result<bool> {
        let Some((parent, name)) = self.parent(path)? else {
            return Ok(false);
        };
        let stat = missing(statat(parent, name, AtFlags::SYMLINK_NOFOLLOW))?;
        Ok(stat.is_some_and(|stat| is_usual(FileType::from_raw_mode(stat.st_mode))))
    }

    /// What is directly in a folder, and whether that is a folder too.
    pub fn list(&mut self, path: &Path) -> io::Result<Vec<(OsString, bool)>> {
        let Some(folder) = self.folder(path)? else {
            return Ok(Vec::new());
        };
        let mut names = Vec::new();
        for entry in Dir::read_from(folder)? {
            let entry = entry?;
            let name = OsString::from_vec(entry.file_name().to_bytes().to_vec());
            if name == "." || name == ".." {
                continue;
            }
            let mut kind = entry.file_type();
            if kind == FileType::Unknown {
                kind = missing(statat(folder, &name, AtFlags::SYMLINK_NOFOLLOW))?
                    .map_or(FileType::Unknown, |stat| {
                        FileType::from_raw_mode(stat.st_mode)
                    });
            }
            if is_usual(kind) {
                names.push((name, kind == FileType::Directory));
            }
        }
        Ok(names)
    }

    /// Writes something new and never replaces anything. Returns whether there was a place for it.
    pub fn write(&mut self, path: &Path, item: Item) -> io::Result<bool> {
        if matches!(item, Item::Folder) {
            return Ok(self.folder(path)?.is_some());
        }
        if let Item::File(mut file) = item {
            let is_executable = is_executable(&file)?;
            return self.write_file(path, is_executable, &mut file);
        }
        let Some((parent, name)) = self.parent(path)? else {
            return Ok(false);
        };
        match item {
            Item::Link(target) => {
                is_new(symlinkat(OsString::from_vec(target), parent, name)).map(|new| new.is_some())
            }
            Item::File(_) | Item::Folder => Ok(true),
        }
    }

    /// The same for a file whose content comes from elsewhere.
    pub fn write_file(
        &mut self,
        path: &Path,
        is_executable: bool,
        content: &mut dyn Read,
    ) -> io::Result<bool> {
        let Some((parent, name)) = self.parent(path)? else {
            return Ok(false);
        };
        let mut mode = Mode::RUSR | Mode::WUSR;
        if is_executable {
            mode |= Mode::XUSR;
        }
        let flags =
            OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC;
        let Some(copy) = is_new(openat(parent, name, flags, mode))? else {
            return Ok(false);
        };
        io::copy(content, &mut File::from(copy))?;
        Ok(true)
    }

    fn parent<'a>(&mut self, path: &'a Path) -> io::Result<Option<(BorrowedFd<'_>, &'a OsStr)>> {
        let (Some(parent), Some(name)) = (path.parent(), path.file_name()) else {
            return Ok(None);
        };
        Ok(self.folder(parent)?.map(|folder| (folder, name)))
    }
}

pub fn is_executable(file: &File) -> io::Result<bool> {
    use std::os::unix::fs::MetadataExt;
    Ok(file.metadata()?.mode() & 0o100 != 0)
}

fn is_usual(kind: FileType) -> bool {
    [
        FileType::RegularFile,
        FileType::Symlink,
        FileType::Directory,
    ]
    .contains(&kind)
}

/// Nothing if there already is something else.
fn is_new<T>(result: rustix::io::Result<T>) -> io::Result<Option<T>> {
    match result {
        Err(Errno::EXIST) => Ok(None),
        result => result.map(Some).map_err(Into::into),
    }
}

/// These errors mean that there is nothing at a path, or something else than a moment ago.
fn missing<T>(result: rustix::io::Result<T>) -> io::Result<Option<T>> {
    match result {
        Ok(value) => Ok(Some(value)),
        Err(Errno::NOENT | Errno::NOTDIR | Errno::LOOP | Errno::INVAL) => Ok(None),
        Err(error) => Err(error.into()),
    }
}

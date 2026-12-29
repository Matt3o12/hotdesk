//! Shows many folders as one, so that a single process can share them with a VM.
//!
//! Only this process and those that it starts see that folder, because they get a view of their own of all files. Nothing
//! changes for the rest of the system, and nothing is left when they have ended. This needs no root, but some systems do
//! not allow it.

use std::{
    ffi::OsString,
    fs,
    os::{fd::AsRawFd, unix::fs::MetadataExt},
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, ensure};
use rustix::{
    fs::{CWD, Mode, OFlags, ResolveFlags, openat2},
    io::{self, Errno},
    mount::{MountFlags, mount, mount_bind_recursive},
    path::Arg,
    process::{getgid, getuid},
    thread::{UnshareFlags, unshare_unsafe},
};

/// A folder that another process holds open, so nobody can replace it.
struct Held {
    name: OsString,
    /// Where it is at the moment
    path: PathBuf,
    /// Stands for the folder as long as it is open
    number: (u64, u64),
}

impl Held {
    /// `link` is the one of Linux for an open file.
    fn new(name: OsString, link: &Path) -> Result<Self> {
        let metadata = fs::metadata(link)?;
        Ok(Self {
            name,
            path: fs::read_link(link)?,
            number: (metadata.dev(), metadata.ino()),
        })
    }

    /// Fails if another folder is at the path by now. The open one cannot be used, because it belongs to the view of the
    /// other process.
    fn show_in(&self, top: &Path) -> Result<()> {
        let flags = OFlags::PATH | OFlags::DIRECTORY | OFlags::CLOEXEC;
        let folder = openat2(
            CWD,
            &self.path,
            flags,
            Mode::empty(),
            ResolveFlags::NO_SYMLINKS,
        )?;
        let source = PathBuf::from(format!("/proc/self/fd/{}", folder.as_raw_fd()));
        let found = fs::metadata(&source)?;
        ensure!(self.number == (found.dev(), found.ino()), "it was replaced");
        let target = top.join(&self.name);
        fs::create_dir(&target)?;
        mount_bind_recursive(&source, &target)?;
        Ok(())
    }
}

/// From now on, `top` contains only these folders for this process, under their names, and nobody can write to them there.
/// Fails if one is gone or was replaced. Each one is given by the link of Linux for an open file.
///
/// The process must not have other threads.
pub fn gather(top: &Path, folders: Vec<(OsString, PathBuf)>) -> Result<()> {
    let folders = folders.into_iter();
    let folders: Vec<_> = folders
        .map(|(name, link)| Held::new(name, &link))
        .collect::<Result<_>>()?;
    enter_own_view()
        .context("this system does not let normal users have their own view of files")?;
    let flags = MountFlags::NOSUID | MountFlags::NODEV;
    mount("none", top, "tmpfs", flags, c"mode=0700").context(
        "this system does not let normal users mount folders in their own view of files",
    )?;
    for folder in folders {
        let path = folder.path.display();
        folder.show_in(top).with_context(|| {
            format!("cannot share {path}. If it was just removed or replaced, please try again")
        })?;
    }
    protect(top).context("cannot make the folders read-only")
}

/// Fails if this system does not allow [`gather`]. Afterwards, this process is only good for ending.
pub fn check() -> Result<()> {
    // Every system has it, and it does not matter what else is there.
    gather(Path::new("/dev"), Vec::new())
}

/// The user stays the same in there. This process has the rights to mount something until it becomes another program.
/// Root keeps them even then, but only for this view.
fn enter_own_view() -> Result<()> {
    let (user, group) = (getuid().as_raw(), getgid().as_raw());
    #[allow(
        unsafe_code,
        reason = "the interface for all namespaces is unsafe because of one that is not used here"
    )]
    // SAFETY: Only a separate table of open files would be a problem.
    unsafe {
        unshare_unsafe(UnshareFlags::NEWUSER | UnshareFlags::NEWNS)?;
    }
    fs::write("/proc/self/setgroups", "deny")?;
    fs::write("/proc/self/uid_map", format!("{user} {user} 1"))?;
    fs::write("/proc/self/gid_map", format!("{group} {group} 1"))?;
    // Because of the new user namespace, Linux only passes on what is mounted or unmounted later in one direction, from
    // the system to here. It does so if the system shares its mounts, as systemd sets it up. Otherwise, a drive that is
    // mounted now stays busy until the session ends.
    //
    // A drive that is mounted inside a shared folder later also appears there, and without the read-only flag. Landlock
    // and virtiofsd still refuse to write contents to it. Landlock cannot prevent changes of permissions, owners, times
    // and attributes, as for every other share.
    Ok(())
}

/// Makes everything below this folder read-only in the view of this process, also what is mounted there at the moment.
fn protect(top: &Path) -> io::Result<()> {
    top.into_with_c_str(|top| {
        // SAFETY: All fields are numbers, and 0 means no change.
        #[allow(unsafe_code, reason = "no safe interface has this call")]
        let mut wanted: libc::mount_attr = unsafe { std::mem::zeroed() };
        wanted.attr_set = libc::MOUNT_ATTR_RDONLY;
        // SAFETY: The path and the attributes live until the call returns, and it only reads them. The size is theirs.
        #[allow(unsafe_code, reason = "no safe interface has this call")]
        let result = unsafe {
            libc::syscall(
                libc::SYS_mount_setattr,
                libc::AT_FDCWD,
                top.as_ptr(),
                libc::AT_RECURSIVE,
                &raw const wanted,
                size_of::<libc::mount_attr>(),
            )
        };
        if result == 0 {
            return Ok(());
        }
        Err(Errno::from_io_error(&std::io::Error::last_os_error()).unwrap_or(Errno::INVAL))
    })
}

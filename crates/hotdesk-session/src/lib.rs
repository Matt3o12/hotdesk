//! One session: start a VM, connect the terminal to a program in it, delete the VM. Or a VM that only
//! prepares a disk for later sessions.
//!
//! `session.rs` has the whole way of a session from top to bottom, and `preparing.rs` that of VMs in which no user works.
//! Both start their VM with `start.rs`, and wait for what happens to it with `vm.rs`. At the end of a session, `storing.rs`
//! has the order in which everything is saved, and `ending.rs` what happens if the user does not want to wait for that.
//!
//! While a session runs, `ports.rs` answers other commands. `running.rs` and `door.rs` have the side of those commands.

mod console;
mod door;
mod editor;
mod ending;
mod files;
mod input;
mod ports;
mod preparing;
mod running;
mod session;
mod signals;
mod start;
mod storing;
mod vm;

#[cfg(test)]
mod integration;

use std::{
    fmt,
    path::{Path, PathBuf},
};

use anyhow::{Result, anyhow, ensure};
use hotdesk_disk::{Progress, Template};
use hotdesk_notice::notice;
use hotdesk_vm::Backend;

use crate::vm::End;
pub use hotdesk_control::Editor;
pub use hotdesk_proxy::Reach;

pub use crate::{
    door::Entrance,
    editor::{Desk, Editing, Lost},
    files::raise_limit,
    input::start_program,
    preparing::{Preparation, prepare, try_out},
    running::{Contact, Oddity, Running, end_dead, oddities, owner, ports, running, url, usage},
    session::{Caches, Paste, Question, UserSession, run},
    signals::Signals,
    vm::LOST_TIMEOUT,
};

/// With less, the system in the VM does not start reliably.
const MIN_MEMORY_MIB: u64 = 128;

/// The VM's disk with its system, in the folder of the image and in that of each run
const DISK: &str = "root.img";

/// Size of the VM's disk. More than the host has is fine, because it only uses space for what
/// is written.
const DISK_SIZE: u64 = 64 << 30;

/// What every VM needs, whatever it is for.
#[derive(Clone)]
pub struct Setup<'a> {
    pub backend: &'a dyn Backend,
    pub tools: Tools,
    /// Folder for everything that hotdesk stores.
    pub cache: PathBuf,
    pub kernel: PathBuf,
    /// Folder with the system disk and the kernel command line that belongs to it.
    pub image: PathBuf,
    /// The disk of a newer version of the system in the image. The VM gets a clone of it. Without one, it gets the system
    /// of the image.
    pub system: Option<PathBuf>,
    /// Where the VM can connect to
    pub reach: Reach,
    pub cpus: u32,
    pub memory_mib: u64,
    /// Whether the VM gives memory back to the host while it runs, which not every platform can do
    pub return_memory: bool,
}

/// A disk with programs that something in the plan looks for in the VM. The VM gets a clone of it, so it can neither change
/// the original nor be disturbed if that is deleted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Programs {
    /// How the VM recognises it, with at most 20 characters
    pub serial: &'static str,
    /// The original on the host
    pub disk: PathBuf,
}

/// Programs on the host.
#[derive(Debug, Clone)]
pub struct Tools {
    pub ssh: PathBuf,
    pub connect: PathBuf,
    pub resize2fs: PathBuf,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    /// The exit status of the program in the VM.
    Exited(u8),
    /// A signal asked hotdesk to end. Everything is cleaned up.
    Stopped(i32),
}

impl Setup<'_> {
    #[must_use]
    pub fn with_system(self, system: Option<PathBuf>) -> Self {
        Self { system, ..self }
    }

    /// Creates a disk with the system of the image.
    pub fn clone_image(&self, target: &Path, signals: &Signals) -> Result<()> {
        self.template().clone_to(
            target,
            &Progress {
                preparing: &|| notice("preparing the disk for new VMs, once per version"),
                waiting: &|| {
                    notice("waiting for another hotdesk, which prepares the disk for new VMs");
                },
                stopped: &|| signals.stop().is_some(),
            },
        )
    }

    /// How the disk for new VMs is made. It is only made when it is needed.
    fn template(&self) -> Template<'_> {
        template(&self.cache, &self.image, &self.tools.resize2fs)
    }
}

/// How the disk for new VMs is made from an image, in the folder for what can be created again
pub fn template<'a>(cache: &Path, image: &Path, resize2fs: &'a Path) -> Template<'a> {
    Template {
        folder: cache.join("templates"),
        image: image.join(DISK),
        size: DISK_SIZE,
        resize2fs,
    }
}

/// A disk that a session names was deleted before the VM could start. Nothing has happened yet, so
/// another one can be used.
#[derive(Debug)]
pub struct DiskGone;

impl fmt::Display for DiskGone {
    fn fmt(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
        formatter.write_str("the prepared disk was deleted")
    }
}

impl std::error::Error for DiskGone {}

fn outcome(result: Result<u8, End>, signals: &Signals) -> Result<Outcome> {
    if let Some(signal) = signals.stop() {
        // Errors are only a consequence.
        return Ok(Outcome::Stopped(signal));
    }
    match result {
        Ok(status) => Ok(Outcome::Exited(status)),
        Err(End::VmLost(error) | End::Failed(error)) => Err(error),
        Err(End::Stopped) => Err(anyhow!("interrupted")),
    }
}

/// Fails if this is too little for any VM. The computer can also have less than a VM should get, which its backend finds
/// out.
pub fn check_memory(mib: u64) -> Result<()> {
    ensure!(
        mib >= MIN_MEMORY_MIB,
        "the VM needs at least {MIN_MEMORY_MIB}MB of memory"
    );
    Ok(())
}

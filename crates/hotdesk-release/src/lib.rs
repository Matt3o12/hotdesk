//! What is common to the versions of all agents, whoever publishes them.
//!
//! Each vendor has a crate of its own that knows its servers and how to check what they send.

mod version;

use std::{ffi::OsString, path::Path};

use anyhow::Result;
use hotdesk_download::Progress;

pub use version::{Channel, Version, Wanted};

/// The place where versions of an agent come from
pub trait Releases {
    /// Keeps what is installed apart from other agents. A short word that never changes
    fn source(&self) -> &'static str;

    /// Asks which version belongs to a channel.
    fn newest(&self, channel: Channel, stopped: &dyn Fn() -> bool) -> Result<Version>;

    /// Creates a disk with this version at `target`. The folder in which that is also gets other files. `started` gets
    /// the number of bytes to download, if the vendor says that.
    fn create_disk(
        &self,
        version: &Version,
        target: &Path,
        mke2fs: &Path,
        started: &dyn Fn(Option<u64>),
        progress: Progress,
    ) -> Result<()>;

    /// Everything that another process needs to find the same place
    fn arguments(&self) -> Vec<OsString>;
}

impl<R: Releases + ?Sized> Releases for Box<R> {
    fn source(&self) -> &'static str {
        (**self).source()
    }

    fn newest(&self, channel: Channel, stopped: &dyn Fn() -> bool) -> Result<Version> {
        (**self).newest(channel, stopped)
    }

    fn create_disk(
        &self,
        version: &Version,
        target: &Path,
        mke2fs: &Path,
        started: &dyn Fn(Option<u64>),
        progress: Progress,
    ) -> Result<()> {
        (**self).create_disk(version, target, mke2fs, started, progress)
    }

    fn arguments(&self) -> Vec<OsString> {
        (**self).arguments()
    }
}

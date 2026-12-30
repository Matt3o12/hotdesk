//! Lets the user paste images and files with Ctrl+V, which a terminal cannot do by itself.
//!
//! The key is the only trigger, so nothing in the VM can ask for the clipboard.

mod delivery;
#[cfg(test)]
mod integration;
mod message;
mod process;

use std::{
    ffi::OsStr,
    path::{Path, PathBuf},
    process::Command,
    time::Duration,
};

pub use crate::delivery::Delivery;

/// The key with Ctrl
pub const KEY: char = 'v';

pub type IsFree = dyn Fn(&Path) -> bool + Send;
pub type Run = dyn Fn(&OsStr) -> Command + Send;

pub struct Setup {
    /// The program `hotdesk-clipboard`
    pub clipboard: PathBuf,
    /// For copies, until they are in the VM. No VM can see it.
    pub folder: PathBuf,
    /// Whether the VM gets this file without a question. The path can come from an agent, which can write to the clipboard
    /// of some terminals. It is asked twice: about the paths in the clipboard, which can contain links and `..`, and need
    /// not exist, and about those that the open files really have. For all other files, the user is asked, and the VM
    /// does not learn what is wrong with them. What is copied is exactly the open files, whatever happens to the paths.
    pub is_free: Box<IsFree>,
    /// How long the question is there before a key counts
    pub delay: Duration,
    /// A command that runs a script for a POSIX shell in the VM, as the user of the program there
    pub run: Box<Run>,
}

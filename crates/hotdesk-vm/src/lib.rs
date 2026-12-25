//! What hotdesk wants from a VM, without saying how a platform provides it.

use std::{path::PathBuf, process::Command};

/// A VM as the rest of hotdesk sees it.
#[derive(Debug, Clone)]
pub struct Machine {
    pub kernel: PathBuf,
    pub cmdline: String,
    pub cpus: u32,
    pub memory_mib: u64,
    /// A raw image that belongs to this VM alone.
    pub disk: PathBuf,
    pub channels: Vec<Channel>,
    /// The vsock port of a guest agent that can set the clock after the host slept.
    pub clock_port: Option<u32>,
}

/// Lets the host connect to a server in the VM.
#[derive(Debug, Clone)]
pub struct Channel {
    /// The vsock port on which the server in the VM listens.
    pub port: u32,
    /// The Unix socket that the backend creates on the host.
    pub socket: PathBuf,
}

/// Runs VMs on one platform.
pub trait Backend {
    /// The command whose process is the VM: the VM runs as long as the process does, and is
    /// gone when it is killed. It writes the VM's console to its standard output, and its own
    /// errors to standard error. It leaves standard input alone.
    ///
    /// Only the program and its arguments are used. The caller chooses the folder, and the
    /// environment is that of hotdesk.
    ///
    /// Fails if the platform cannot provide such a VM, for example because it has less memory.
    fn command(&self, machine: &Machine) -> anyhow::Result<Command>;
}

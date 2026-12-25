//! What hotdesk wants from a VM, without saying how a platform provides it.

use std::{os::fd::OwnedFd, path::PathBuf, process::Command, thread::available_parallelism};

use anyhow::ensure;

/// A VM as the rest of hotdesk sees it.
#[derive(Debug, Clone)]
pub struct Machine {
    pub kernel: PathBuf,
    pub cmdline: String,
    pub cpus: u32,
    pub memory_mib: u64,
    /// They belong to this VM alone. The first one is the system's.
    pub disks: Vec<Disk>,
    pub channels: Vec<Channel>,
    pub shares: Vec<Share>,
    /// The vsock port of a guest agent that can set the clock after the host slept.
    pub clock_port: Option<u32>,
    /// The VM can run VMs of its own. Only if [`Backend::check_nesting`] succeeds.
    pub nested: bool,
}

impl Machine {
    /// Fails if the host has less than the VM should get. `host` is what messages call it. Its memory is not
    /// compared if it is not known.
    pub fn check_resources(&self, host: &str, memory_mib: Option<u64>) -> anyhow::Result<()> {
        if let Ok(cpus) = available_parallelism() {
            ensure!(
                usize::try_from(self.cpus)? <= cpus.get(),
                "a VM with {} CPUs is not possible, {host} has {cpus}",
                self.cpus
            );
        }
        if let Some(memory_mib) = memory_mib {
            ensure!(
                self.memory_mib <= memory_mib,
                "a VM with {} MB of memory is not possible, {host} has {memory_mib} MB",
                self.memory_mib
            );
        }
        Ok(())
    }
}

/// A file that the VM sees as a disk, in the format that `hotdesk-disk` uses for VMs on this platform. It does
/// not have to exist before the VM starts.
#[derive(Debug, Clone)]
pub struct Disk {
    pub path: PathBuf,
    /// The VM can recognise the disk by this serial number, which has at most 20 characters. The order of the
    /// disks is not certain, except for the first one.
    pub serial: Option<&'static str>,
}

/// Connects a vsock port with a Unix socket on the host.
#[derive(Debug, Clone)]
pub struct Channel {
    pub direction: Direction,
    pub port: u32,
    pub socket: PathBuf,
}

/// Who opens the connections of a channel. When one side has finished sending, the other has to
/// notice it, and can still send.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    /// The host connects to a server in the VM. The backend creates the socket.
    ToVm,
    /// The VM connects to a server on the host, which creates the socket before the VM starts.
    ToHost,
}

/// A folder of the host that the VM can mount.
#[derive(Debug, Clone)]
pub struct Share {
    /// Tells the VM which one it is.
    pub tag: String,
    /// The real path, without links. A backend must fail if it leads to another folder by now:
    /// a VM that is already running may be able to replace it.
    pub folder: PathBuf,
    /// The host has to refuse all writes, even those of root in the VM. A backend that cannot
    /// do this must fail.
    pub read_only: bool,
}

/// How to start a VM.
#[derive(Debug)]
pub struct Launch {
    /// Only the program and its arguments are used. The caller chooses the folder, and the
    /// environment is that of hotdesk.
    pub command: Command,
    /// Have to stay open as long as the VM runs.
    pub open: Vec<OwnedFd>,
}

/// Runs VMs on one platform.
pub trait Backend {
    /// The command whose process is the VM: the VM runs as long as the process does, and is
    /// gone when it is killed. It writes the VM's console to its standard output, and its own
    /// errors to standard error. It leaves standard input alone.
    ///
    /// Fails if the platform cannot provide such a VM, for example because it has less memory.
    fn command(&self, machine: &Machine) -> anyhow::Result<Launch>;

    /// Fails with the reason if VMs of this platform cannot run VMs of their own. This is quick, but not free.
    fn check_nesting(&self) -> anyhow::Result<()>;

    /// What the host has to send first on each connection to this port of the VM. One line comes back, and only
    /// then the connection belongs to the server in the VM.
    fn greeting(&self, _port: u32) -> Option<String> {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refuses_more_than_the_host_has() {
        let check = |cpus, memory_mib, host| {
            let machine = Machine {
                kernel: PathBuf::new(),
                cmdline: String::new(),
                cpus,
                memory_mib,
                disks: Vec::new(),
                channels: Vec::new(),
                shares: Vec::new(),
                clock_port: None,
                nested: false,
            };
            let result = machine.check_resources("this computer", host);
            result.map_err(|error| error.to_string())
        };
        let error = check(100_000, 1, None).unwrap_err();
        assert!(
            error.contains("100000 CPUs is not possible, this computer has"),
            "{error}"
        );
        let error = check(1, 200, Some(100)).unwrap_err();
        assert!(
            error.contains("200 MB of memory is not possible, this computer has 100 MB"),
            "{error}"
        );
        assert_eq!(check(1, 100, Some(100)), Ok(()));
        assert_eq!(check(1, 200, None), Ok(()));
    }
}

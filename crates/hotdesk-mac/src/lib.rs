//! Describes VMs to the helper `hotdesk-mac-vm`, which runs them with Apple's Virtualization framework.
//!
//! hotdesk itself never loads the framework, because only the helper has the entitlement for it.
#![cfg(target_os = "macos")]

mod arguments;
#[cfg(test)]
mod integration;
mod shared;

use std::{
    ffi::OsStr,
    os::unix::ffi::OsStrExt,
    path::{Path, PathBuf},
    process::Command,
};

use anyhow::{Result, bail, ensure};
use hotdesk_vm::{Backend, Launch, Machine, Returning, compare_resources, output};

pub use arguments::read;

/// What the helper can do. The arguments of the first one describe the VM.
pub const RUN: &str = "run";
pub const CHECK: &str = "check";
pub const CHECK_NESTING: &str = "check-nesting";
pub const CHECK_TRANSLATOR: &str = "check-translator";

/// macOS stores the path of a socket in 104 bytes, including the zero at the end.
const MAX_SOCKET_PATH: usize = 103;

/// Every supported Mac has at least this much memory.
const SMALLEST_MAC_MIB: u64 = 8 << 10;

#[derive(Debug)]
pub struct Mac {
    helper: PathBuf,
}

impl Mac {
    pub fn new(helper: PathBuf) -> Self {
        Self { helper }
    }

    fn ask(&self, question: &str) -> Result<()> {
        let output = output(Command::new(&self.helper).arg(question))?;
        let errors = String::from_utf8_lossy(&output.stderr);
        let reason = match errors.trim() {
            "" => format!(
                "{} does not work ({})",
                self.helper.display(),
                output.status
            ),
            errors => errors.to_owned(),
        };
        ensure!(output.status.success(), "{reason}");
        Ok(())
    }
}

impl Backend for Mac {
    fn command(&self, machine: &Machine) -> Result<Launch> {
        self.check_resources(machine.cpus, machine.memory_mib)?;
        if machine.return_memory {
            self.returning()?;
        }
        for channel in &machine.channels {
            check_socket(&channel.socket)?;
        }
        let mut machine = machine.clone();
        let mut open = Vec::new();
        let mut hold = |folder: &mut PathBuf| {
            let (path, file) = shared::open(folder)?;
            *folder = path;
            open.push(file);
            anyhow::Ok(())
        };
        for share in &mut machine.shares {
            hold(&mut share.folder)?;
        }
        if let Some(group) = &mut machine.group {
            for (_, folder) in &mut group.folders {
                hold(folder)?;
            }
        }
        let mut command = Command::new(&self.helper);
        command.arg(RUN).args(arguments::write(&machine));
        Ok(Launch { command, open })
    }

    fn check(&self) -> Result<()> {
        self.ask(CHECK)
    }

    /// The framework would refuse these as well, but does not say what is possible.
    fn check_resources(&self, cpus: u32, memory_mib: u64) -> Result<()> {
        let available = (memory_mib > SMALLEST_MAC_MIB)
            .then(host_memory_mib)
            .flatten();
        compare_resources(cpus, memory_mib, "this Mac", available)
    }

    fn check_nesting(&self) -> Result<()> {
        self.ask(CHECK_NESTING)
    }

    fn check_translator(&self) -> Result<()> {
        self.ask(CHECK_TRANSLATOR)
    }

    /// The framework can take memory from a VM, but its process keeps it.
    fn returning(&self) -> Result<Returning> {
        bail!("VMs on a Mac cannot return memory while they run")
    }
}

/// All memory of this computer. Nothing if it cannot be found out. The framework has the last word then.
pub fn host_memory_mib() -> Option<u64> {
    let output = Command::new("/usr/sbin/sysctl")
        .args(["-n", "hw.memsize"])
        .output()
        .ok()?;
    let bytes: u64 = String::from_utf8(output.stdout).ok()?.trim().parse().ok()?;
    Some(bytes >> 20)
}

fn check_socket(path: &Path) -> Result<()> {
    let length = AsRef::<OsStr>::as_ref(path).as_bytes().len();
    ensure!(
        length <= MAX_SOCKET_PATH,
        "this path is too long for a socket, {MAX_SOCKET_PATH} bytes are possible: {}",
        path.display()
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use hotdesk_vm::{Channel, Direction, Group, Share};

    fn machine() -> Machine {
        Machine {
            owner: "/run/lock".into(),
            kernel: "/kernel".into(),
            cmdline: String::new(),
            cpus: 1,
            memory_mib: 2048,
            return_memory: false,
            disks: Vec::new(),
            channels: Vec::new(),
            shares: Vec::new(),
            group: None,
            clock_port: None,
            nested: false,
            translator: None,
        }
    }

    fn command(machine: &Machine) -> Result<Launch> {
        Mac::new("helper".into()).command(machine)
    }

    #[test]
    fn a_folder_is_named_by_its_number() {
        let share = |read_only| Share {
            tag: "tag".into(),
            folder: "/Users".into(),
            read_only,
        };
        let shares = vec![share(false), share(true)];
        let launch = command(&Machine {
            shares,
            ..machine()
        });
        let launch = launch.unwrap();
        assert_eq!(launch.open.len(), 2);
        let arguments = launch.command.get_args().map(ToOwned::to_owned);
        let mut arguments = arguments.collect::<Vec<_>>().into_iter();
        assert_eq!(arguments.next().unwrap(), RUN);
        let found = read(arguments).unwrap().shares;
        assert!(found.iter().all(|share| share.folder.starts_with("/.vol")));
        assert_eq!([false, true], [found[0].read_only, found[1].read_only]);
    }

    #[test]
    fn all_folders_of_a_group_have_to_be_there() {
        let command = |paths: &[&str]| {
            let folders = paths.iter().map(|path| ("name".into(), path.into()));
            command(&Machine {
                group: Some(Group {
                    tag: "many".into(),
                    folders: folders.collect(),
                }),
                ..machine()
            })
        };
        assert_eq!(command(&["/Users", "/Library"]).unwrap().open.len(), 2);
        // The second one is a link.
        for path in ["/missing", "/tmp"] {
            let error = command(&["/Users", path]).unwrap_err();
            assert!(error.to_string().contains(path), "{error}");
        }
    }

    #[test]
    fn refuses_more_than_the_host_has() {
        let error = command(&Machine {
            cpus: 100_000,
            ..machine()
        });
        let error = error.unwrap_err().to_string();
        assert!(error.contains("100000 CPUs is not possible"), "{error}");
    }

    #[test]
    fn refuses_a_path_that_is_too_long_for_a_socket() {
        let with_socket = |length: usize| {
            let channel = Channel {
                direction: Direction::ToVm,
                port: 22,
                socket: format!("/{}", "a".repeat(length - 1)).into(),
            };
            command(&Machine {
                channels: vec![channel],
                ..machine()
            })
        };
        assert!(with_socket(103).is_ok());
        assert!(with_socket(104).is_err());
    }
}

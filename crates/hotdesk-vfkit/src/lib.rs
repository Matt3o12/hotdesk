//! Describes VMs to vfkit, which runs them with Apple's Virtualization framework.

mod shared;

use std::{
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

use anyhow::{Context, Result, bail, ensure};
use hotdesk_vm::{Backend, Direction, Launch, Machine, check_program, compare_resources};

/// macOS stores the path of a socket in 104 bytes, including the zero at the end.
const MAX_SOCKET_PATH: usize = 103;

/// Every supported Mac has at least this much memory.
const SMALLEST_MAC_MIB: u64 = 8 << 10;

/// Apple's framework accepts 23 next to the other devices, and otherwise only says that something
/// is invalid.
const MAX_SHARES: usize = 20;

/// No value that vfkit knows. It repeats it in its message.
const WRONG_OPTION: &str = "nesting-works";

/// No folder that exists. vfkit repeats it in its message.
const MISSING_FOLDER: &str = "/hotdesk/rosetta-works";

/// Older ones have a Rosetta that ends every program with "unhandled auxillary vector type 29" if the kernel is
/// Linux 6.13 or newer.
const OLDEST_MACOS_FOR_ROSETTA: u32 = 26;

#[derive(Debug)]
pub struct Vfkit {
    program: PathBuf,
}

impl Vfkit {
    pub fn new(program: PathBuf) -> Self {
        Self { program }
    }
}

impl Backend for Vfkit {
    fn command(&self, machine: &Machine) -> Result<Launch> {
        ensure!(
            !machine.cmdline.contains('"'),
            "vfkit cannot pass on a kernel command line with quotes"
        );
        self.check_resources(machine.cpus, machine.memory_mib)?;

        let mut command = Command::new(&self.program);
        command
            .args(["--log-level", "error"])
            .args(["--cpus", &machine.cpus.to_string()])
            .args(["--memory", &machine.memory_mib.to_string()])
            // vfkit insists on an initrd, but it may be empty.
            .arg("--bootloader")
            .arg(format!(
                "linux,kernel={},initrd=/dev/null,cmdline=\"{}\"",
                option_value(&machine.kernel)?,
                machine.cmdline
            ))
            .args(["--device", "virtio-rng"])
            .args(["--device", "virtio-serial,logFilePath=/dev/fd/1"]);
        for disk in &machine.disks {
            let serial = disk.serial.map(|serial| format!(",deviceId={serial}"));
            command.arg("--device").arg(format!(
                "virtio-blk,path={}{}",
                option_value(&disk.path)?,
                serial.unwrap_or_default()
            ));
        }
        for channel in &machine.channels {
            // vfkit's words say what the host does.
            let direction = match channel.direction {
                Direction::ToVm => "connect",
                Direction::ToHost => "listen",
            };
            command.arg("--device").arg(format!(
                "virtio-vsock,port={},socketURL={},{direction}",
                channel.port,
                socket_path(&channel.socket)?
            ));
        }
        self.check_shares(machine.shares.len())?;
        let mut open = Vec::new();
        for share in &machine.shares {
            let (path, file) = shared::open(&share.folder)?;
            open.push(file);
            // A vfkit that does not know "readOnly" refuses to start.
            let read_only = if share.read_only { ",readOnly" } else { "" };
            command.arg("--device").arg(format!(
                "virtio-fs,sharedDir={path},mountTag={}{read_only}",
                share.tag
            ));
        }
        if let Some(tag) = machine.translator {
            // Without "install", vfkit never installs it.
            command
                .arg("--device")
                .arg(format!("rosetta,mountTag={tag}"));
        }
        if machine.nested {
            command.arg("--nested");
        }
        if let Some(port) = machine.clock_port {
            command.args(["--timesync", &format!("vsockPort={port}")]);
        }
        Ok(Launch { command, open })
    }

    fn check(&self) -> Result<()> {
        check_program(&self.program)
    }

    /// vfkit would refuse these as well, but bury the reason under its usage text.
    fn check_resources(&self, cpus: u32, memory_mib: u64) -> Result<()> {
        let available = (memory_mib > SMALLEST_MAC_MIB)
            .then(host_memory_mib)
            .flatten();
        compare_resources(cpus, memory_mib, "this Mac", available)
    }

    fn check_shares(&self, count: usize) -> Result<()> {
        ensure!(
            count <= MAX_SHARES,
            "a VM can use at most {MAX_SHARES} folders of this Mac, and this one needs {count}"
        );
        Ok(())
    }

    /// Only vfkit can ask Apple's framework. It does so before it looks at the option for the clock, which is wrong
    /// here, so there is never a VM.
    fn check_nesting(&self) -> Result<()> {
        let output = Command::new(&self.program)
            .args(["--log-level", "error"])
            .args(["--kernel", "/dev/null", "--initrd", "/dev/null"])
            .args(["--kernel-cmdline", "none", "--nested"])
            .args(["--timesync", WRONG_OPTION])
            .stdin(Stdio::null())
            .output()
            .with_context(|| format!("cannot run {}", self.program.display()))?;
        let errors = String::from_utf8_lossy(&output.stderr);
        // The rest is its usage text.
        let reason = errors.lines().next().unwrap_or("no reason given");
        if reason.contains(WRONG_OPTION) {
            return Ok(());
        }
        ensure!(
            !reason.contains("nested virtualization is not supported"),
            "this Mac cannot run VMs inside of a VM. That needs an M3 chip or a newer one, and macOS 15 or newer"
        );
        bail!("vfkit cannot tell whether this Mac runs VMs inside of a VM: {reason}")
    }

    /// Only vfkit can ask Apple's framework. It looks at one device after the other, and the second one is wrong here,
    /// so there is never a VM.
    fn check_translator(&self) -> Result<()> {
        check_macos(macos_version())?;
        let output = Command::new(&self.program)
            .args(["--log-level", "error"])
            // A Linux kernel would have to be a real one.
            .args(["--bootloader", "efi,variable-store=/dev/null"])
            .args(["--device", "rosetta,mountTag=rosetta"])
            .arg("--device")
            .arg(format!(
                "virtio-fs,sharedDir={MISSING_FOLDER},mountTag=missing"
            ))
            .stdin(Stdio::null())
            .output()
            .with_context(|| format!("cannot run {}", self.program.display()))?;
        let errors = String::from_utf8_lossy(&output.stderr);
        // The rest is its usage text.
        let reason = errors.lines().next().unwrap_or("no reason given");
        if reason.contains(MISSING_FOLDER) {
            return Ok(());
        }
        ensure!(
            !reason.contains("rosetta is not installed"),
            "Rosetta is not installed on this Mac. To install it, run 'softwareupdate --install-rosetta'"
        );
        ensure!(
            !reason.contains("rosetta is not supported"),
            "this Mac has no Rosetta for Linux"
        );
        bail!("vfkit cannot tell whether this Mac has Rosetta: {reason}")
    }
}

/// Fails if the Rosetta of this macOS does not work with the kernel of the VMs. vfkit has the last word if the version
/// is not known.
fn check_macos(version: Option<u32>) -> Result<()> {
    if let Some(version) = version {
        ensure!(
            version >= OLDEST_MACOS_FOR_ROSETTA,
            "Rosetta only works in these VMs with macOS {OLDEST_MACOS_FOR_ROSETTA} or newer, and this Mac has \
             macOS {version}"
        );
    }
    Ok(())
}

/// Only the first number. Nothing if it cannot be found out.
fn macos_version() -> Option<u32> {
    let output = Command::new("/usr/bin/sw_vers")
        .arg("-productVersion")
        .output()
        .ok()?;
    let version = String::from_utf8(output.stdout).ok()?;
    version.split('.').next()?.trim().parse().ok()
}

/// Nothing if it cannot be found out. vfkit has the last word then.
fn host_memory_mib() -> Option<u64> {
    let output = Command::new("/usr/sbin/sysctl")
        .args(["-n", "hw.memsize"])
        .output()
        .ok()?;
    let bytes: u64 = String::from_utf8(output.stdout).ok()?.trim().parse().ok()?;
    Some(bytes >> 20)
}

/// vfkit separates options with commas and has no way to escape one.
fn option_value(path: &Path) -> Result<&str> {
    let text = path
        .to_str()
        .with_context(|| format!("vfkit needs a path in UTF-8: {}", path.display()))?;
    ensure!(
        !text.contains([',', '"']),
        "vfkit cannot use a path with a comma or a quote: {text}"
    );
    Ok(text)
}

/// vfkit treats the path as a URL, and creates the socket somewhere else if a character is
/// special there.
fn socket_path(path: &Path) -> Result<&str> {
    let text = option_value(path)?;
    let plain = |c: char| c.is_ascii_alphanumeric() || "/-_.~".contains(c);
    if !text.starts_with('/') || !text.chars().all(plain) {
        bail!("this path contains characters that cannot be used for a socket: {text}");
    }
    ensure!(
        text.len() <= MAX_SOCKET_PATH,
        "this path is too long for a socket, {MAX_SOCKET_PATH} bytes are possible: {text}"
    );
    Ok(text)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, os::unix::fs::PermissionsExt};

    #[cfg(target_os = "macos")]
    use hotdesk_vm::Share;
    use hotdesk_vm::{Channel, Disk};

    #[cfg(target_os = "macos")]
    fn share(read_only: bool) -> Share {
        Share {
            tag: "tag".into(),
            folder: "/Users".into(),
            read_only,
        }
    }

    fn disk(path: &str, serial: Option<&'static str>) -> Disk {
        Disk {
            path: path.into(),
            serial,
        }
    }

    fn machine() -> Machine {
        Machine {
            kernel: "/kernel".into(),
            cmdline: "console=hvc0 root=/dev/vda".into(),
            cpus: 1,
            memory_mib: 2048,
            disks: vec![
                disk("/run dir/root.img", None),
                disk("/run dir/other.img", Some("other")),
            ],
            channels: vec![
                Channel {
                    direction: Direction::ToVm,
                    port: 22,
                    socket: "/run/ssh.sock".into(),
                },
                Channel {
                    direction: Direction::ToHost,
                    port: 1080,
                    socket: "/run/net.sock".into(),
                },
            ],
            shares: Vec::new(),
            clock_port: Some(1024),
            nested: false,
            translator: None,
        }
    }

    /// Stands in for vfkit, and always fails with this message.
    fn failing(folder: &Path, message: &str) -> Vfkit {
        let program = folder.join("vfkit");
        let script = format!("#!/bin/sh\necho '{message}' >&2\necho Usage: >&2\nexit 1\n");
        fs::write(&program, script).unwrap();
        fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).unwrap();
        Vfkit::new(program)
    }

    fn arguments(machine: &Machine) -> Result<Vec<String>> {
        Ok(Vfkit::new("vfkit".into())
            .command(machine)?
            .command
            .get_args()
            .map(|arg| arg.to_str().unwrap().to_owned())
            .collect())
    }

    #[test]
    fn describes_the_machine() {
        let arguments = arguments(&machine()).unwrap();
        let position = |text: &str| arguments.iter().position(|a| a == text);
        assert!(
            position("virtio-blk,path=/run dir/root.img")
                < position("virtio-blk,path=/run dir/other.img,deviceId=other")
        );
        for expected in [
            "linux,kernel=/kernel,initrd=/dev/null,cmdline=\"console=hvc0 root=/dev/vda\"",
            "virtio-blk,path=/run dir/root.img",
            "virtio-vsock,port=22,socketURL=/run/ssh.sock,connect",
            "virtio-vsock,port=1080,socketURL=/run/net.sock,listen",
            "vsockPort=1024",
        ] {
            assert!(arguments.iter().any(|a| a == expected), "{expected}");
        }
        assert_eq!(position("--nested"), None);
    }

    #[test]
    fn finds_out_whether_vms_can_run_others() {
        let nested = Machine {
            nested: true,
            ..machine()
        };
        assert!(arguments(&nested).unwrap().contains(&"--nested".to_owned()));

        let check = |message: &str| {
            let folder = tempfile::tempdir().unwrap();
            failing(folder.path(), message).check_nesting()
        };
        assert!(check("Error: unknown option for timesync parameter: nesting-works").is_ok());
        for (message, reason) in [
            (
                "Error: nested virtualization is not supported",
                "an M3 chip",
            ),
            ("Error: unknown flag: --nested", "unknown flag"),
        ] {
            let error = check(message).unwrap_err().to_string();
            assert!(
                error.contains(reason) && !error.contains("Usage"),
                "{error}"
            );
        }
    }

    #[test]
    fn an_old_macos_has_no_translator_that_works() {
        let error = check_macos(Some(15)).unwrap_err().to_string();
        assert!(error.contains("macOS 26 or newer"), "{error}");
        assert!(error.ends_with("this Mac has macOS 15"), "{error}");
        assert!(check_macos(Some(26)).is_ok());
        assert!(check_macos(None).is_ok());
    }

    #[test]
    fn finds_out_whether_there_is_a_translator() {
        let translating = Machine {
            translator: Some("tag"),
            ..machine()
        };
        let device = "rosetta,mountTag=tag".to_owned();
        assert!(arguments(&translating).unwrap().contains(&device));

        if check_macos(macos_version()).is_err() {
            return;
        }
        let check = |message: &str| {
            let folder = tempfile::tempdir().unwrap();
            failing(folder.path(), message).check_translator()
        };
        let works = format!("Error: stat {MISSING_FOLDER}: no such file or directory");
        assert!(check(&works).is_ok());
        for (message, reason) in [
            ("Error: rosetta is not installed", "softwareupdate"),
            ("Error: rosetta is not supported", "no Rosetta for Linux"),
            ("Error: something else", "something else"),
        ] {
            let error = check(message).unwrap_err().to_string();
            assert!(
                error.contains(reason) && !error.contains("Usage"),
                "{error}"
            );
        }
    }

    #[test]
    #[cfg(target_os = "macos")]
    fn shares_folders() {
        let with_shares = |shares| {
            arguments(&Machine {
                shares,
                ..machine()
            })
        };
        let arguments = with_shares(vec![share(false), share(true)]).unwrap();
        let shares: Vec<_> = arguments
            .iter()
            .filter(|a| a.starts_with("virtio-fs,sharedDir=/.vol/"))
            .collect();
        assert!(shares[0].ends_with(",mountTag=tag"), "{shares:?}");
        assert!(shares[1].ends_with(",mountTag=tag,readOnly"), "{shares:?}");

        assert!(with_shares(vec![share(false); MAX_SHARES]).is_ok());
        assert!(with_shares(vec![share(false); MAX_SHARES + 1]).is_err());
    }

    #[test]
    fn refuses_more_than_the_host_has() {
        let cpus = Machine {
            cpus: 100_000,
            ..machine()
        };
        let error = arguments(&cpus).unwrap_err().to_string();
        assert!(error.contains("100000 CPUs is not possible"), "{error}");

        let memory = Machine {
            memory_mib: 1 << 40,
            ..machine()
        };
        // Other systems do not have the command that tells the amount.
        assert_eq!(arguments(&memory).is_err(), cfg!(target_os = "macos"));
    }

    #[test]
    fn refuses_what_vfkit_would_misunderstand() {
        let with_disk = |path: &str| Machine {
            disks: vec![disk(path, None)],
            ..machine()
        };
        assert!(arguments(&with_disk("/a,b/root.img")).is_err());

        let with_socket = |path: String| Machine {
            channels: vec![Channel {
                direction: Direction::ToVm,
                port: 22,
                socket: path.into(),
            }],
            ..machine()
        };
        assert!(arguments(&with_socket("/a b/ssh.sock".into())).is_err());
        assert!(arguments(&with_socket("ssh.sock".into())).is_err());
        assert!(arguments(&with_socket(format!("/{}", "a".repeat(102)))).is_ok());
        assert!(arguments(&with_socket(format!("/{}", "a".repeat(103)))).is_err());
    }
}

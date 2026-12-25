//! Describes VMs to vfkit, which runs them with Apple's Virtualization framework.

use std::{
    path::{Path, PathBuf},
    process::Command,
    thread::available_parallelism,
};

use anyhow::{Context, Result, bail, ensure};
use hotdesk_vm::{Backend, Machine};

/// macOS stores the path of a socket in 104 bytes, including the zero at the end.
const MAX_SOCKET_PATH: usize = 103;

/// Every supported Mac has at least this much memory.
const SMALLEST_MAC_MIB: u64 = 8 << 10;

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
    fn command(&self, machine: &Machine) -> Result<Command> {
        ensure!(
            !machine.cmdline.contains('"'),
            "vfkit cannot pass on a kernel command line with quotes"
        );
        check_resources(machine)?;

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
            .args(["--device", "virtio-serial,logFilePath=/dev/fd/1"])
            .arg("--device")
            .arg(format!("virtio-blk,path={}", option_value(&machine.disk)?));

        for channel in &machine.channels {
            command.arg("--device").arg(format!(
                "virtio-vsock,port={},socketURL={},connect",
                channel.port,
                socket_path(&channel.socket)?
            ));
        }
        if let Some(port) = machine.clock_port {
            command.args(["--timesync", &format!("vsockPort={port}")]);
        }
        Ok(command)
    }
}

/// vfkit would refuse these as well, but bury the reason under its usage text.
fn check_resources(machine: &Machine) -> Result<()> {
    if let Ok(cpus) = available_parallelism() {
        ensure!(
            usize::try_from(machine.cpus)? <= cpus.get(),
            "a VM with {} CPUs is not possible, this Mac has {cpus}",
            machine.cpus
        );
    }
    if machine.memory_mib > SMALLEST_MAC_MIB
        && let Some(memory_mib) = host_memory_mib()
    {
        ensure!(
            machine.memory_mib <= memory_mib,
            "a VM with {} MB of memory is not possible, this Mac has {memory_mib} MB",
            machine.memory_mib
        );
    }
    Ok(())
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
    use hotdesk_vm::Channel;

    fn machine() -> Machine {
        Machine {
            kernel: "/kernel".into(),
            cmdline: "console=hvc0 root=/dev/vda".into(),
            cpus: 1,
            memory_mib: 2048,
            disk: "/run dir/root.img".into(),
            channels: vec![Channel {
                port: 22,
                socket: "/run/ssh.sock".into(),
            }],
            clock_port: Some(1024),
        }
    }

    fn arguments(machine: &Machine) -> Result<Vec<String>> {
        Ok(Vfkit::new("vfkit".into())
            .command(machine)?
            .get_args()
            .map(|arg| arg.to_str().unwrap().to_owned())
            .collect())
    }

    #[test]
    fn describes_the_machine() {
        let arguments = arguments(&machine()).unwrap();
        for expected in [
            "linux,kernel=/kernel,initrd=/dev/null,cmdline=\"console=hvc0 root=/dev/vda\"",
            "virtio-blk,path=/run dir/root.img",
            "virtio-vsock,port=22,socketURL=/run/ssh.sock,connect",
            "vsockPort=1024",
        ] {
            assert!(arguments.iter().any(|a| a == expected), "{expected}");
        }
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
            disk: path.into(),
            ..machine()
        };
        assert!(arguments(&with_disk("/a,b/root.img")).is_err());

        let with_socket = |path: String| Machine {
            channels: vec![Channel {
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

//! What hotdesk wants from a VM, without saying how a platform provides it.

use std::{
    io::{Read, Write},
    os::{fd::OwnedFd, unix::net::UnixStream},
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
    sync::mpsc::channel,
    thread::{available_parallelism, spawn},
    time::Duration,
};

use anyhow::{Context, bail, ensure};
use rustix::process::{Pid, Signal, kill_process};

/// A VM as the rest of hotdesk sees it.
#[derive(Debug, Clone)]
pub struct Machine {
    /// Another process holds an exclusive lock on this file as long as hotdesk lives. The VM must not outlive that.
    pub owner: PathBuf,
    pub kernel: PathBuf,
    pub cmdline: String,
    pub cpus: u32,
    pub memory_mib: u64,
    /// They belong to this VM alone. The first one is the system's.
    pub disks: Vec<Disk>,
    pub channels: Vec<Channel>,
    pub shares: Vec<Share>,
    /// One more device
    pub group: Option<Group>,
    /// The vsock port of a guest agent that can set the clock after the host slept.
    pub clock_port: Option<u32>,
    /// The VM can run VMs of its own. Only if [`Backend::check_nesting`] succeeds.
    pub nested: bool,
    /// The tag of one more share, with the platform's translator for programs of `x86_64`. Only if
    /// [`Backend::check_translator`] succeeds.
    pub translator: Option<&'static str>,
}

/// Fails if the host has less than a VM should get. `host` is what messages call it. Its memory is not compared if
/// it is not known.
pub fn compare_resources(
    cpus: u32,
    memory_mib: u64,
    host: &str,
    host_memory_mib: Option<u64>,
) -> anyhow::Result<()> {
    if let Ok(available) = available_parallelism() {
        ensure!(
            usize::try_from(cpus)? <= available.get(),
            "a VM with {cpus} CPUs is not possible, {host} has {available}"
        );
    }
    if let Some(available) = host_memory_mib {
        ensure!(
            memory_mib <= available,
            "a VM with {memory_mib} MB of memory is not possible, {host} has {available} MB"
        );
    }
    Ok(())
}

/// Every platform can provide this many next to the other devices. Apple's framework accepts one more, which Rosetta
/// needs. After that, it only says that something is invalid.
const MAX_SHARES: usize = 21;
const MAX_SHARES_AND_DISKS: usize = 22;

/// Fails if a VM cannot get that many folders of the host, or disks besides that of the system.
pub fn check_devices(shares: usize, disks: usize) -> anyhow::Result<()> {
    ensure!(
        shares <= MAX_SHARES,
        "a VM can use at most {MAX_SHARES} folders of the host, and this one needs {shares}"
    );
    ensure!(
        shares + disks <= MAX_SHARES_AND_DISKS,
        "a VM can have at most {MAX_SHARES_AND_DISKS} folders of the host and disks together, and this one needs \
         {shares} and {disks}. Caches with the same key share a disk"
    );
    Ok(())
}

/// How long a program may take that only answers a question
const ANSWER_TIMEOUT: Duration = Duration::from_secs(10);

/// Runs a program that ends by itself, and returns its result and what it says. Fails if it does not end.
pub fn output(command: &mut Command) -> anyhow::Result<Output> {
    output_within(command, ANSWER_TIMEOUT)
}

fn output_within(command: &mut Command, timeout: Duration) -> anyhow::Result<Output> {
    let name = command.get_program().display().to_string();
    let child = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .with_context(|| format!("cannot run {name}"))?;
    let pid = child.id();
    let (sender, receiver) = channel();
    // Not even killing it helps for certain, so nobody waits for this thread.
    spawn(move || sender.send(child.wait_with_output()));
    if let Ok(output) = receiver.recv_timeout(timeout) {
        return output.with_context(|| format!("cannot run {name}"));
    }
    // It has only just not ended, so this is still its ID.
    if let Some(pid) = i32::try_from(pid).ok().and_then(Pid::from_raw) {
        let _ = kill_process(pid, Signal::KILL);
    }
    bail!(
        "{name} (process {pid}) did not end within {} seconds",
        timeout.as_secs()
    )
}

/// Fails if a program that a backend needs does not run. It has to know the option `--version`.
pub fn check_program(program: &Path) -> anyhow::Result<()> {
    let output = output(Command::new(program).arg("--version"))?;
    ensure!(
        output.status.success(),
        "{} does not work ({}): {}",
        program.display(),
        output.status,
        String::from_utf8_lossy(&output.stderr).trim()
    );
    Ok(())
}

/// A file that the VM sees as a disk, in the format that `hotdesk-disk` uses for VMs on this platform. It does
/// not have to exist before the VM starts.
#[derive(Debug, Clone)]
pub struct Disk {
    pub path: PathBuf,
    /// The VM can recognise the disk by this serial number, which has at most 20 characters. The order of the
    /// disks is not certain, except for the first one.
    pub serial: Option<String>,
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

/// More than an answer needs.
const LONGEST_ANSWER: usize = 100;

/// Sends the [`Backend::greeting`] and reads the line that comes back. What follows is from the server.
pub fn greet(connection: &mut UnixStream, greeting: &[u8]) -> anyhow::Result<()> {
    connection.write_all(&[greeting, b"\n"].concat())?;
    let mut answer = Vec::new();
    while !answer.ends_with(b"\n") {
        ensure!(answer.len() < LONGEST_ANSWER, "its answer is too long");
        let mut byte = [0];
        connection.read_exact(&mut byte)?;
        answer.extend(byte);
    }
    ensure!(answer.starts_with(b"OK "), "it refuses the connection");
    Ok(())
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

/// Many folders of the host on one device. The VM sees each of them under its name, and nothing that is around them.
/// The host refuses all writes. Only if [`Backend::check_groups`] succeeds.
#[derive(Debug, Clone)]
pub struct Group {
    pub tag: String,
    /// Names, and real paths as in [`Share::folder`]. A backend must fail in the same cases.
    pub folders: Vec<(String, PathBuf)>,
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
    /// The command whose process is the VM: the VM runs as long as the process does, and ends
    /// when it is killed, or when hotdesk ends, however that happens. If the system can still use
    /// the disks after that, it has to hold an exclusive lock on them as long. The process writes
    /// the VM's console to its standard output, and its own errors to standard error. It leaves
    /// standard input alone.
    ///
    /// hotdesk only looks for these locks on regular files directly in the folder of the run, so all disks have to be there.
    ///
    /// Fails if the platform cannot provide such a VM, for example because it has less memory.
    fn command(&self, machine: &Machine) -> anyhow::Result<Launch>;

    /// Fails with the reason if this computer cannot run VMs. Starts none, so another reason can still show later.
    fn check(&self) -> anyhow::Result<()>;

    /// Fails if this computer has less than a VM should get. [`Backend::command`] does the same.
    fn check_resources(&self, cpus: u32, memory_mib: u64) -> anyhow::Result<()>;

    /// Fails with the reason if VMs of this platform cannot run VMs of their own. This is quick, but not free.
    fn check_nesting(&self) -> anyhow::Result<()>;

    /// Fails with the reason if the platform has no translator that VMs can use. This is quick, but not free.
    fn check_translator(&self) -> anyhow::Result<()>;

    /// Fails with the reason if this system does not allow a [`Group`]. This is quick, but not free.
    fn check_groups(&self) -> anyhow::Result<()> {
        Ok(())
    }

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
            let result = compare_resources(cpus, memory_mib, "this computer", host);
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

    #[test]
    fn folders_and_disks_share_a_limit() {
        for (shares, disks) in [(21, 0), (21, 1), (2, 20)] {
            assert!(check_devices(shares, disks).is_ok(), "{shares} {disks}");
        }
        let error = |shares, disks| check_devices(shares, disks).unwrap_err().to_string();
        assert!(error(22, 0).contains("at most 21 folders of the host"));
        assert!(error(21, 2).contains("this one needs 21 and 2"));
        assert!(error(1, 22).contains("at most 22 folders"));
    }

    #[test]
    fn a_program_has_to_run() {
        let check = |name: &str| check_program(Path::new(name));
        let error = check("/missing/program").unwrap_err().to_string();
        assert_eq!(error, "cannot run /missing/program");
        // It fails with every argument.
        assert!(check("false").is_err());
        assert!(check("true").is_ok());
    }

    #[test]
    fn a_program_that_does_not_end_is_given_up() {
        let script = |script| {
            let mut command = Command::new("sh");
            command.args(["-c", script]);
            output_within(&mut command, Duration::from_millis(300))
        };
        assert_eq!(script("echo error >&2").unwrap().stderr, b"error\n");
        let error = script("exec sleep 60").unwrap_err().to_string();
        assert!(error.contains("did not end within"), "{error}");
        // The process that is left keeps the output open.
        assert!(script("sleep 5 & exec sleep 60").is_err());
    }

    #[test]
    fn only_the_answer_to_the_greeting_is_read() {
        let (mut connection, mut other_end) = UnixStream::pair().unwrap();
        other_end.write_all(b"OK 5\nSSH-2.0").unwrap();
        greet(&mut connection, b"CONNECT 22").unwrap();
        let mut found = [0; 11];
        other_end.read_exact(&mut found).unwrap();
        assert_eq!(&found, b"CONNECT 22\n");
        drop(other_end);
        let mut rest = String::new();
        connection.read_to_string(&mut rest).unwrap();
        assert_eq!(rest, "SSH-2.0");

        for answer in ["SSH-2.0\n".into(), "OK\n".into(), "OK ".repeat(100)] {
            let (mut connection, mut other_end) = UnixStream::pair().unwrap();
            other_end.write_all(answer.as_bytes()).unwrap();
            assert!(greet(&mut connection, b"CONNECT 22").is_err(), "{answer}");
        }

        // Nobody listens.
        let (mut connection, other_end) = UnixStream::pair().unwrap();
        drop(other_end);
        assert!(greet(&mut connection, b"CONNECT 23").is_err());
    }
}

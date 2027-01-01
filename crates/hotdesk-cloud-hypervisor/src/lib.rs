//! Describes VMs to Cloud Hypervisor, which runs them with KVM.
//!
//! Each device with shared folders needs a process of its own, virtiofsd. The helper `hotdesk-start-vm` starts them, and then
//! becomes the hypervisor.
#![cfg(target_os = "linux")]

pub mod confine;
pub mod gather;
mod shared;

use std::{
    ffi::OsString,
    fmt::Write as _,
    fs::{self, File},
    io::ErrorKind,
    os::{fd::AsRawFd, unix::fs::symlink},
    path::{Path, PathBuf},
    process::Command,
};

use anyhow::{Context, Result, bail, ensure};
use hotdesk_vm::{
    Backend, Direction, Launch, Machine, Returning, check_program, compare_resources,
};

/// Linux stores the path of a socket in 108 bytes, including the zero at the end.
const MAX_SOCKET_PATH: usize = 107;

const KVM: &str = "/dev/kvm";

/// Where Linux shows the parameters of its parts.
const MODULES: &str = "/sys/module";

/// Whether Linux uses huge pages for memory that programs share. That of a VM is such memory.
const SHARED_HUGE_PAGES: &str = "/sys/kernel/mm/transparent_hugepage/shmem_enabled";

const NO_NESTING: &str = "this computer cannot run VMs inside of a VM. That needs a processor and a Linux kernel that \
                          support it, and it may have to be turned on";

#[derive(Debug)]
pub struct CloudHypervisor {
    pub program: PathBuf,
    pub virtiofsd: PathBuf,
    /// The helper `hotdesk-start-vm`.
    pub start: PathBuf,
}

impl CloudHypervisor {
    fn describe(&self, machine: &Machine) -> Result<Launch> {
        let socket = connect_channels(machine)?;

        // Everything ends with this process.
        let own = std::process::id();
        let mut command = Command::new(&self.start);
        command.args(["vm", &own.to_string()]).arg(&self.virtiofsd);
        let mut open = Vec::new();
        let mut folders = Vec::<OsString>::new();
        for (position, share) in machine.shares.iter().enumerate() {
            let folder = shared::open(&share.folder)?;
            let path = socket_path(&socket, &format!("_fs{position}"))?;
            command
                .arg(&path)
                // The folder that was opened, whatever is at its path by now.
                .arg(format!("/proc/{own}/fd/{}/.", folder.as_raw_fd()))
                .arg(if share.read_only { "ro" } else { "rw" });
            folders.push(format!("tag={},socket={path}", share.tag).into());
            open.push(folder);
        }
        if let Some(group) = &machine.group {
            let path = socket_path(&socket, "_group")?;
            // Nothing that shares folders needs the other files of this VM, so the folder with them can be covered.
            let top = Path::new(&socket)
                .parent()
                .context("a socket needs a folder")?;
            command.arg(&path).arg(top).arg("group");
            for (name, folder) in &group.folders {
                let folder = shared::open(folder)?;
                let link = format!("/proc/{own}/fd/{}", folder.as_raw_fd());
                command.args([name, &link]);
                open.push(folder);
            }
            folders.push(format!("tag={},socket={path}", group.tag).into());
        }

        command
            .arg("--")
            .arg(&self.program)
            .arg("--kernel")
            .arg(&machine.kernel)
            .args(["--cmdline", &machine.cmdline])
            .arg("--cpus")
            .arg(format!(
                "boot={}{}",
                machine.cpus,
                if machine.nested { ",nested=on" } else { "" }
            ))
            // Shared with virtiofsd. With huge pages, a VM inside another one starts in less than a second instead
            // of many.
            .arg("--memory")
            .arg(format!("size={}M,shared=on,thp=on", machine.memory_mib))
            .args(if machine.return_memory {
                // The VM always has all of its memory. It only tells the host which parts are free, so that it never has to
                // wait for somebody to get them back.
                &["--balloon", "size=0,free_page_reporting=on"] as &[&str]
            } else {
                &[]
            })
            .args(["--console", "file=/dev/fd/1"])
            .args(["--serial", "off"])
            // A restart would end the session anyway, and take longer to notice.
            .args(["--guest-reset-action", "exit-vmm"])
            // The number does not matter, because only this VM's process knows it.
            .args(["--vsock", &format!("cid=3,socket={socket}")])
            .arg("--disk");
        for disk in &machine.disks {
            let serial = disk
                .serial
                .as_ref()
                .map(|serial| format!(",serial={serial}"));
            // The type is always given. Otherwise, a VM could choose it with what it writes to its disk.
            command.arg(format!(
                "path={},image_type=qcow2,backing_files=on{}",
                option_value(&disk.path)?,
                serial.unwrap_or_default()
            ));
        }
        if !folders.is_empty() {
            command.arg("--fs").args(folders);
        }
        Ok(Launch { command, open })
    }
}

impl Backend for CloudHypervisor {
    fn command(&self, machine: &Machine) -> Result<Launch> {
        check_kvm(Path::new(KVM))?;
        confine::check()?;
        self.check_resources(machine.cpus, machine.memory_mib)?;
        if machine.translator.is_some() {
            self.check_translator()?;
        }
        self.describe(machine)
    }

    fn check(&self) -> Result<()> {
        check_kvm(Path::new(KVM))?;
        confine::check()?;
        check_program(&self.program)?;
        check_program(&self.virtiofsd)
    }

    fn check_resources(&self, cpus: u32, memory_mib: u64) -> Result<()> {
        compare_resources(cpus, memory_mib, "this computer", host_memory_mib())
    }

    /// The hypervisor creates a VM before it looks at the kernel, which is empty here, so nothing ever runs.
    fn check_nesting(&self) -> Result<()> {
        check_kvm(Path::new(KVM))?;
        // There, the hypervisor starts the VM without a complaint, and KVM is just missing in it.
        if cfg!(target_arch = "x86_64") {
            check_nesting_of_kvm(Path::new(MODULES))?;
        }
        let output = hotdesk_vm::output(
            Command::new(&self.program)
                .args(["--cpus", "boot=1,nested=on", "--memory", "size=64M"])
                .args([
                    "--kernel",
                    "/dev/null",
                    "--console",
                    "off",
                    "--serial",
                    "off",
                ]),
        )?;
        explain_nesting(&String::from_utf8_lossy(&output.stderr))
    }

    fn check_translator(&self) -> Result<()> {
        if cfg!(target_arch = "x86_64") {
            bail!(
                "only Macs with an Apple processor have Rosetta. This computer runs programs for x86_64 without it"
            )
        }
        bail!("only Macs with an Apple processor have Rosetta, and this is another system")
    }

    fn returning(&self) -> Result<Returning> {
        Ok(cost_of_returning(Path::new(SHARED_HUGE_PAGES)))
    }

    fn check_groups(&self) -> Result<()> {
        let output = hotdesk_vm::output(Command::new(&self.start).arg("check-group"))?;
        let errors = String::from_utf8_lossy(&output.stderr);
        // The causes come after it, and only repeat what Linux says.
        let reason = errors.lines().next().unwrap_or_default();
        ensure!(
            output.status.success(),
            "{}",
            reason.trim_start_matches("Error: ")
        );
        Ok(())
    }

    fn greeting(&self, port: u32) -> Option<String> {
        Some(format!("CONNECT {port}"))
    }
}

/// The hypervisor has one socket for all connections to the VM, and the greeting says to which port. So all other sockets
/// for them are links to the first. For those of the VM to the host, it uses a socket next to it, with the port in its
/// name. Returns the first one.
fn connect_channels(machine: &Machine) -> Result<String> {
    let mut to_vm = machine
        .channels
        .iter()
        .filter(|channel| channel.direction == Direction::ToVm);
    let first = to_vm
        .next()
        .context("a VM needs a socket for connections to it")?;
    let socket = socket_path(option_value(&first.socket)?, "")?;
    let link = |original: &Path, link: &Path| {
        symlink(original, link).with_context(|| format!("cannot create {}", link.display()))
    };
    for channel in to_vm {
        link(&first.socket, &channel.socket)?;
    }
    for channel in &machine.channels {
        if channel.direction == Direction::ToHost {
            let path = socket_path(&socket, &format!("_{}", channel.port))?;
            link(&channel.socket, Path::new(&path))?;
        }
    }
    Ok(socket)
}

/// `errors` is what the hypervisor says about a nested VM with an empty kernel.
fn explain_nesting(errors: &str) -> Result<()> {
    if errors.contains("Cannot load the kernel") {
        return Ok(());
    }
    ensure!(
        !errors.contains("Nested virtualization requested but not supported"),
        NO_NESTING
    );
    // The last line is the cause of all others.
    let reason = errors.lines().last().unwrap_or("no reason given").trim();
    bail!("the hypervisor cannot tell whether this computer runs VMs inside of a VM: {reason}")
}

/// Small pages take the host much longer to provide again. The setting lists all choices, with the one that counts in
/// brackets. The hypervisor asks for huge pages, so it gets them unless they are off for everybody. If Linux does not have
/// the setting, it has no huge pages.
fn cost_of_returning(setting: &Path) -> Returning {
    let text = fs::read_to_string(setting).unwrap_or_default();
    let works = ["[always]", "[within_size]", "[advise]", "[force]"];
    if works.iter().any(|choice| text.contains(choice)) {
        return Returning::Cheap;
    }
    let mut reason = "this computer does not use huge pages for shared memory".to_owned();
    if !text.is_empty() {
        let _ = write!(
            reason,
            ". 'advise' in {} changes that, until it restarts",
            setting.display()
        );
    }
    Returning::Slow(reason)
}

/// On `x86_64`, KVM has a part for each vendor of processors, which says whether its VMs can run others. Only the one
/// for this processor is there.
fn check_nesting_of_kvm(modules: &Path) -> Result<()> {
    let is_on = ["kvm_amd", "kvm_intel"].iter().any(|module| {
        fs::read_to_string(modules.join(module).join("parameters/nested"))
            .is_ok_and(|value| matches!(value.trim(), "1" | "Y"))
    });
    ensure!(is_on, NO_NESTING);
    Ok(())
}

fn check_kvm(device: &Path) -> Result<()> {
    let name = device.display();
    match File::options().read(true).write(true).open(device) {
        Ok(_) => Ok(()),
        Err(error) if error.kind() == ErrorKind::NotFound => bail!(
            "this computer cannot run VMs, because {name} is missing. Virtualization may be turned off in its \
             firmware. If this is a VM itself, it needs nested virtualization"
        ),
        Err(error) if error.kind() == ErrorKind::PermissionDenied => bail!(
            "you may not start VMs, because you have no access to {name}. Usually, the members of the group \
             that it belongs to have it, often called kvm"
        ),
        Err(error) => Err(error).with_context(|| format!("cannot use {name}")),
    }
}

/// All memory of this computer. Nothing if it cannot be found out.
pub fn host_memory_mib() -> Option<u64> {
    let text = fs::read_to_string("/proc/meminfo").ok()?;
    let line = text
        .lines()
        .find_map(|line| line.strip_prefix("MemTotal:"))?;
    let kib: u64 = line.trim().strip_suffix(" kB")?.parse().ok()?;
    Some(kib >> 10)
}

/// Options are separated with commas, and quotes and brackets have a meaning too.
fn option_value(path: &Path) -> Result<&str> {
    let text = path
        .to_str()
        .with_context(|| format!("the hypervisor needs a path in UTF-8: {}", path.display()))?;
    ensure!(
        !text.contains([',', '"', '[', ']']),
        "the hypervisor cannot use a path with a comma, a quote or a bracket: {text}"
    );
    Ok(text)
}

fn socket_path(start: &str, end: &str) -> Result<String> {
    let path = format!("{start}{end}");
    ensure!(
        path.len() <= MAX_SOCKET_PATH,
        "this path is too long for a socket, {MAX_SOCKET_PATH} bytes are possible: {path}"
    );
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use hotdesk_vm::{Channel, Disk, Group, Share};

    fn machine(folder: &Path) -> Machine {
        Machine {
            owner: folder.join("lock"),
            kernel: "/kernel, too".into(),
            cmdline: "console=hvc0 root=/dev/vda".into(),
            cpus: 1,
            memory_mib: 512,
            return_memory: false,
            disks: vec![
                Disk {
                    path: "/run dir/root.img".into(),
                    serial: None,
                },
                Disk {
                    path: "/run dir/other.img".into(),
                    serial: Some("other".into()),
                },
            ],
            channels: vec![
                Channel {
                    direction: Direction::ToVm,
                    port: 22,
                    socket: folder.join("ssh.sock"),
                },
                Channel {
                    direction: Direction::ToVm,
                    port: 1081,
                    socket: folder.join("fwd.sock"),
                },
                Channel {
                    direction: Direction::ToHost,
                    port: 1080,
                    socket: folder.join("net.sock"),
                },
            ],
            shares: Vec::new(),
            group: None,
            clock_port: Some(1024),
            nested: false,
            translator: None,
        }
    }

    #[test]
    fn each_channel_has_a_socket() {
        let folder = tempfile::tempdir().unwrap();
        let socket = connect_channels(&machine(folder.path())).unwrap();
        assert_eq!(Path::new(&socket), folder.path().join("ssh.sock"));
        let link = fs::read_link(format!("{socket}_1080")).unwrap();
        assert_eq!(link, folder.path().join("net.sock"));
        let link = fs::read_link(folder.path().join("fwd.sock")).unwrap();
        assert_eq!(link, Path::new(&socket));
    }

    #[test]
    fn a_missing_or_closed_kvm_is_explained() {
        use std::os::unix::fs::PermissionsExt;
        let folder = tempfile::tempdir().unwrap();
        let device = folder.path().join("kvm");
        let error = || check_kvm(&device).unwrap_err().to_string();
        assert!(error().contains("nested virtualization"));
        fs::write(&device, "").unwrap();
        assert!(check_kvm(&device).is_ok());
        fs::set_permissions(&device, fs::Permissions::from_mode(0o400)).unwrap();
        assert!(error().contains("no access"));
    }

    #[test]
    fn the_part_of_kvm_for_the_processor_decides_about_nesting() {
        for (module, value, works) in [
            ("kvm_amd", "1\n", true),
            ("kvm_amd", "0\n", false),
            ("kvm_intel", "Y\n", true),
            ("kvm_intel", "N\n", false),
            ("kvm", "Y\n", false),
        ] {
            let modules = tempfile::tempdir().unwrap();
            let parameters = modules.path().join(module).join("parameters");
            fs::create_dir_all(&parameters).unwrap();
            fs::write(parameters.join("nested"), value).unwrap();
            let result = check_nesting_of_kvm(modules.path());
            assert_eq!(result.is_ok(), works, "{module}: {value}");
        }
    }

    #[test]
    fn finds_out_whether_vms_can_run_others() {
        assert!(
            explain_nesting("0: Error booting VM\n1: Cannot load the kernel into memory\n").is_ok()
        );
        for (errors, reason) in [
            (
                "Nested virtualization requested but not supported\n",
                "needs a processor",
            ),
            ("0: Failed\n  1: Out of memory\n", ": 1: Out of memory"),
            ("", "no reason given"),
        ] {
            let error = explain_nesting(errors).unwrap_err().to_string();
            assert!(error.contains(reason), "{error}");
        }
    }

    #[test]
    fn huge_pages_make_it_cheap_to_return_memory() {
        let folder = tempfile::tempdir().unwrap();
        let setting = folder.path().join("shmem_enabled");
        let choices = ["always", "within_size", "advise", "never", "deny", "force"];
        for (chosen, is_cheap) in choices.iter().zip([true, true, true, false, false, true]) {
            let text = choices.join(" ").replace(chosen, &format!("[{chosen}]"));
            fs::write(&setting, format!("{text}\n")).unwrap();
            let found = cost_of_returning(&setting);
            assert_eq!(found == Returning::Cheap, is_cheap, "{text}");
        }
        fs::write(&setting, choices.join(" ").replace("never", "[never]")).unwrap();
        let Returning::Slow(reason) = cost_of_returning(&setting) else {
            panic!("no huge pages");
        };
        assert!(reason.contains(setting.to_str().unwrap()), "{reason}");
        // Nobody can change what is not there.
        fs::remove_file(&setting).unwrap();
        let reason = "this computer does not use huge pages for shared memory".to_owned();
        assert_eq!(cost_of_returning(&setting), Returning::Slow(reason));
    }

    #[test]
    fn finds_out_the_memory_of_the_host() {
        assert!(host_memory_mib().is_some_and(|memory| memory > 100));
    }

    #[test]
    fn refuses_paths_that_would_be_misunderstood() {
        for path in ["/a,b", "/a\"b", "/a[b"] {
            assert!(option_value(Path::new(path)).is_err(), "{path}");
        }
        assert!(socket_path(&"a".repeat(103), "_fs1").is_ok());
        assert!(socket_path(&"a".repeat(104), "_fs1").is_err());
    }

    #[test]
    fn describes_the_machine() {
        let folder = tempfile::tempdir().unwrap();
        let folder = fs::canonicalize(folder.path()).unwrap();
        let shares = [false, true].map(|read_only| Share {
            tag: "tag".into(),
            folder: folder.clone(),
            read_only,
        });
        let group = Group {
            tag: "many".into(),
            folders: vec![("5".into(), folder.clone())],
        };
        let backend = CloudHypervisor {
            program: "ch".into(),
            virtiofsd: "virtiofsd".into(),
            start: "start".into(),
        };
        let launch = backend
            .describe(&Machine {
                shares: shares.into(),
                group: Some(group),
                nested: true,
                return_memory: true,
                ..machine(&folder)
            })
            .unwrap();
        assert_eq!(launch.open.len(), 3);
        let arguments: Vec<_> = launch
            .command
            .get_args()
            .map(|argument| argument.to_str().unwrap())
            .collect();
        for expected in [
            "group",
            "5",
            "/kernel, too",
            "boot=1,nested=on",
            "size=0,free_page_reporting=on",
            "path=/run dir/root.img,image_type=qcow2,backing_files=on",
            "path=/run dir/other.img,image_type=qcow2,backing_files=on,serial=other",
            "ro",
            "rw",
        ] {
            assert!(arguments.contains(&expected), "{expected}: {arguments:?}");
        }
    }
}

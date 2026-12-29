//! Helper that hotdesk runs on Linux to start a VM. It starts a process for each device with shared folders, and then
//! becomes the hypervisor.
//!
//! Nothing of this survives hotdesk, however hotdesk ends: Linux kills the hypervisor when hotdesk is gone, and
//! the processes for the folders when the hypervisor is.
//!
//!   hotdesk-start-vm vm PARENT VIRTIOFSD [SOCKET SHARED]... -- PROGRAM [ARGUMENT]...
//!   hotdesk-start-vm share PARENT VIRTIOFSD SHARED
//!   hotdesk-start-vm confined PARENT VIRTIOFSD SHARED
//!   hotdesk-start-vm check-group
//!
//! `share` and `confined` get the socket as their standard input. `share` watches over a process that is `confined`: if
//! it fails, programs in the VM would wait for their files forever.
//!
//! `SHARED` is `FOLDER rw|ro`, or `FOLDER group [NAME FOLDER]...` for many folders on one device, which come last. They
//! cover the first one for the process that shares them. The last task finds out whether this system allows that.

#[cfg(target_os = "linux")]
fn main() -> anyhow::Result<()> {
    linux::main()
}

#[cfg(not(target_os = "linux"))]
fn main() -> anyhow::Result<()> {
    anyhow::bail!("this only works on Linux")
}

#[cfg(target_os = "linux")]
mod linux {
    use std::{
        env,
        ffi::{OsStr, OsString},
        fs::{self, File},
        iter,
        os::{
            fd::OwnedFd,
            unix::{net::UnixListener, process::CommandExt},
        },
        path::Path,
        process::{self, Command, Stdio},
    };

    use anyhow::{Context, Result, bail};
    use hotdesk_cloud_hypervisor::{
        confine::confine,
        gather::{self, gather},
    };
    use rustix::process::{
        Pid, Signal, getgid, getppid, getuid, kill_process, set_parent_process_death_signal,
    };

    /// The user in the VM has this number, and so does their group.
    const GUEST: u32 = 1000;
    /// The access to many folders. Nobody can write to them.
    const GROUP: &str = "group";
    /// All numbers that a user can have
    const ALL: u32 = u32::MAX;

    pub fn main() -> Result<()> {
        let arguments = &mut env::args_os().skip(1).peekable();
        let task = next(arguments)?;
        if task == "check-group" {
            return gather::check();
        }
        let parent = next(arguments)?;
        let vm = end_with(&parent)?;
        let virtiofsd = next(arguments)?;
        match task.to_str() {
            Some("vm") => loop {
                let socket = next(arguments)?;
                if socket == "--" {
                    let program = next(arguments)?;
                    return become_program(Command::new(program).args(arguments));
                }
                let mut shared = vec![virtiofsd.clone(), next(arguments)?, next(arguments)?];
                if shared.last().is_some_and(|access| access == GROUP) {
                    shared.extend(iter::from_fn(|| arguments.next_if(|name| name != "--")));
                }
                share(&socket, &shared)?;
            },
            Some("share") => {
                let folder = next(arguments)?;
                let name = if arguments.peek().is_some_and(|access| access == GROUP) {
                    "the other worktrees".to_owned()
                } else {
                    fs::canonicalize(&folder)?.display().to_string()
                };
                watch(vm, &name, [virtiofsd, folder].into_iter().chain(arguments))
            }
            Some("confined") => {
                let (folder, access) = (next(arguments)?, next(arguments)?);
                let writable = if access == GROUP {
                    let mut folders = Vec::new();
                    while let Some(name) = arguments.next() {
                        folders.push((name, next(arguments)?.into()));
                    }
                    gather(Path::new(&folder), folders)?;
                    false
                } else {
                    is_writable(&access)?
                };
                let folder = File::open(folder).context("cannot open the folder")?;
                // virtiofsd checks at its start whether it can look up files safely, and needs a folder that it can
                // read for that. By its number, the folder would be out of reach later.
                rustix::process::fchdir(&folder)?;
                confine(&folder, writable)?;
                become_program(&mut virtiofsd_command(&virtiofsd, writable))
            }
            _ => bail!("unknown task {}", task.display()),
        }
    }

    fn next(arguments: &mut impl Iterator<Item = OsString>) -> Result<OsString> {
        let next = arguments.next();
        next.context("this helper is only meant to be run by hotdesk")
    }

    fn become_program(command: &mut Command) -> Result<()> {
        let error = command.exec();
        Err(error).with_context(|| format!("cannot run {}", command.get_program().display()))
    }

    /// Lets Linux kill this process when its parent ends. That stays so when it becomes another program.
    fn end_with(parent: &OsStr) -> Result<Pid> {
        set_parent_process_death_signal(Some(Signal::KILL))?;
        // It could have ended before.
        getppid()
            .filter(|current| *parent == *current.as_raw_nonzero().to_string())
            .context("the process that has started this one has ended")
    }

    /// Starts to share folders. The hypervisor can connect to the socket at once.
    fn share(socket: &OsStr, arguments: &[OsString]) -> Result<()> {
        let listener = UnixListener::bind(socket)
            .with_context(|| format!("cannot create {}", socket.display()))?;
        this_helper("share")?
            .args(arguments)
            // Not the file that shows whether the VM still runs
            .stdin(Stdio::from(OwnedFd::from(listener)))
            // Only the VM's console
            .stdout(Stdio::null())
            .spawn()
            .context("cannot share a folder")?;
        Ok(())
    }

    /// Ends the VM if one of its folders is no longer shared.
    fn watch(vm: Pid, name: &str, arguments: impl Iterator<Item = OsString>) -> Result<()> {
        let status = this_helper("confined")?.args(arguments).status()?;
        // This is so when the VM has ended.
        if status.success() {
            return Ok(());
        }
        eprintln!("the program that shares {name} with the VM has failed ({status})");
        // It still runs, or this process would have ended with it.
        kill_process(vm, Signal::KILL)?;
        Ok(())
    }

    fn this_helper(task: &str) -> Result<Command> {
        let mut command = Command::new(env::current_exe()?);
        command.args([task, &process::id().to_string()]);
        Ok(command)
    }

    fn is_writable(access: &OsStr) -> Result<bool> {
        match access.to_str() {
            Some("rw") => Ok(true),
            Some("ro") => Ok(false),
            _ => bail!("unknown access {}", access.display()),
        }
    }

    /// Shares the current folder through the socket in its standard input.
    fn virtiofsd_command(program: &OsStr, writable: bool) -> Command {
        let mut command = Command::new(program);
        command
            .args(["--fd=0", "--shared-dir=."])
            // Everything else needs root or more namespaces than some systems allow, and does not accept an open
            // folder. See `confine` for what replaces it.
            .arg("--sandbox=none")
            // Only root could use them, and not for a folder that is itself shared with a VM.
            .arg("--inode-file-handles=never")
            .arg("--log-level=error");
        // Whoever writes in the VM, the files belong to the user on the host. In the VM, everything belongs to
        // the user there.
        for (option, host) in [
            ("--translate-uid", getuid().as_raw()),
            ("--translate-gid", getgid().as_raw()),
        ] {
            command
                .arg(format!("{option}=squash-guest:0:{host}:{ALL}"))
                .arg(format!("{option}=squash-host:0:{GUEST}:{ALL}"));
        }
        if !writable {
            command.arg("--readonly");
        }
        command
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn only_a_writable_folder_can_be_changed() {
            for (access, is_read_only) in [("rw", false), ("ro", true)] {
                let writable = is_writable(access.as_ref()).unwrap();
                let command = virtiofsd_command("virtiofsd".as_ref(), writable);
                let found = command.get_args().any(|argument| argument == "--readonly");
                assert_eq!(found, is_read_only, "{access}");
            }
            assert!(is_writable("".as_ref()).is_err());
            assert!(is_writable("RO".as_ref()).is_err());
        }

        #[test]
        fn only_the_real_parent_counts() {
            assert!(end_with("1x".as_ref()).is_err());
        }
    }
}

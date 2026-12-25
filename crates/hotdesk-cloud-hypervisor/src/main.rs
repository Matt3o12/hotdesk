//! Helper that hotdesk runs on Linux to start a VM. It starts a process for each shared folder, and then becomes
//! the hypervisor.
//!
//! Nothing of this survives hotdesk, however hotdesk ends: Linux kills the hypervisor when hotdesk is gone, and
//! the processes for the folders when the hypervisor is.
//!
//!   hotdesk-start-vm vm PARENT VIRTIOFSD [SOCKET FOLDER rw|ro]... -- PROGRAM [ARGUMENT]...
//!   hotdesk-start-vm share PARENT VIRTIOFSD FOLDER rw|ro
//!   hotdesk-start-vm confined PARENT VIRTIOFSD FOLDER rw|ro
//!
//! The last two get the socket as their standard input. `share` watches over a process that is `confined`: if it
//! fails, programs in the VM would wait for their files forever.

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
        os::{
            fd::OwnedFd,
            unix::{net::UnixListener, process::CommandExt},
        },
        process::{self, Command, Stdio},
    };

    use anyhow::{Context, Result, bail};
    use hotdesk_cloud_hypervisor::confine::confine;
    use rustix::process::{
        Pid, Signal, getgid, getppid, getuid, kill_process, set_parent_process_death_signal,
    };

    /// The user in the VM has this number, and so does their group.
    const GUEST: u32 = 1000;
    /// All numbers that a user can have
    const ALL: u32 = u32::MAX;

    pub fn main() -> Result<()> {
        let mut arguments = env::args_os().skip(1);
        let mut next = || {
            arguments
                .next()
                .context("this helper is only meant to be run by hotdesk")
        };
        let task = next()?;
        let parent = end_with(&next()?)?;
        let virtiofsd = next()?;
        match task.to_str() {
            Some("vm") => loop {
                let socket = next()?;
                if socket == "--" {
                    let program = next()?;
                    return become_program(Command::new(program).args(arguments));
                }
                share(&virtiofsd, &socket, &next()?, &next()?)?;
            },
            Some("share") => watch(parent, &[virtiofsd, next()?, next()?]),
            Some("confined") => {
                let folder = File::open(next()?).context("cannot open the folder")?;
                let writable = is_writable(&next()?)?;
                // virtiofsd checks at its start whether it can look up files safely, and needs a folder that it can
                // read for that. By its number, the folder would be out of reach later.
                rustix::process::fchdir(&folder)?;
                confine(&folder, writable)?;
                become_program(&mut virtiofsd_command(&virtiofsd, writable))
            }
            _ => bail!("unknown task {}", task.display()),
        }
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

    /// Shares one folder. The hypervisor can connect to the socket at once.
    fn share(virtiofsd: &OsStr, socket: &OsStr, folder: &OsStr, access: &OsStr) -> Result<()> {
        let listener = UnixListener::bind(socket)
            .with_context(|| format!("cannot create {}", socket.display()))?;
        this_helper("share")?
            .args([virtiofsd, folder, access])
            // Not the file that shows whether the VM still runs
            .stdin(Stdio::from(OwnedFd::from(listener)))
            // Only the VM's console
            .stdout(Stdio::null())
            .spawn()
            .context("cannot share a folder")?;
        Ok(())
    }

    /// Ends the VM if one of its folders is no longer shared.
    fn watch(vm: Pid, arguments: &[OsString; 3]) -> Result<()> {
        let [_, folder, _] = arguments;
        let name = fs::canonicalize(folder)?;
        let status = this_helper("confined")?.args(arguments).status()?;
        // This is so when the VM has ended.
        if status.success() {
            return Ok(());
        }
        let name = name.display();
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

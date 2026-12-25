//! Folder and VM process of one run, and what is left of earlier ones.
//!
//! Two locks tell what is still alive. They end with the process that holds them, however it
//! ends:
//!
//! - `lock` is held by hotdesk itself. If it is free, the run is dead.
//! - `vm` is held by the VM's process, which also wrote its process ID into it. If hotdesk was
//!   killed, the VM goes on. The process ID is only used while the lock is held: its owner is
//!   alive then, so the ID cannot belong to another process by now.

use std::{
    fs::{self, DirBuilder, File, TryLockError},
    io::{self, ErrorKind, PipeReader},
    os::unix::{
        fs::{DirBuilderExt, FileExt},
        process::CommandExt,
    },
    path::{Path, PathBuf},
    process::{Child, Command, ExitStatus},
    thread::sleep,
    time::{Duration, Instant},
};

use anyhow::{Context, Result, ensure};
use rustix::process::{Pid, Signal, kill_process};

const RUN_LOCK: &str = "lock";
const VM_LOCK: &str = "vm";

/// Others hold the lock on all runs only for a moment, or until a VM is killed.
const LOCK_TIMEOUT: Duration = Duration::from_secs(5);

/// A process that was killed is gone almost immediately, unless the system is in trouble.
const KILL_TIMEOUT: Duration = Duration::from_secs(5);

/// A run that belongs to this process. Dropping it stops the VM and deletes the folder.
#[derive(Debug)]
pub struct Run {
    path: PathBuf,
    vm: Option<Child>,
    _lock: File,
}

impl Run {
    /// Creates a folder in `runs`, which only the user can open. Gives up soon after `stopped`
    /// returns true.
    pub fn create(runs: &Path, stopped: &dyn Fn() -> bool) -> Result<Self> {
        let _guard = lock_all(runs, stopped)?;
        let path = new_folder(runs)
            .with_context(|| format!("cannot create a folder in {}", runs.display()))?;
        let lock = File::create_new(path.join(RUN_LOCK))?;
        lock.lock()?;
        Ok(Self {
            path,
            vm: None,
            _lock: lock,
        })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Starts the VM. The result is everything that it writes to standard output and error.
    pub fn start_vm(&mut self, command: &Command) -> Result<PipeReader> {
        let vm_lock = File::create_new(self.path.join(VM_LOCK))?;
        vm_lock.lock()?;

        let (reader, writer) = io::pipe()?;
        // The shell becomes the VM's process. There is no moment at which the process runs, but
        // its ID is not written down.
        let mut shell = Command::new("/bin/sh");
        shell
            .args(["-c", "echo $$ >&0; exec \"$@\"", "sh"])
            .arg(command.get_program())
            .args(command.get_args())
            .current_dir(&self.path)
            // This file descriptor is what holds the lock from now on.
            .stdin(vm_lock)
            .stdout(writer.try_clone()?)
            .stderr(writer)
            // Ctrl-C in the terminal is meant for hotdesk.
            .process_group(0);
        self.vm = Some(shell.spawn().context("cannot start the VM's process")?);
        Ok(reader)
    }

    /// The result of the VM's process if it has ended.
    pub fn vm_exit(&mut self) -> Result<Option<ExitStatus>> {
        match &mut self.vm {
            Some(vm) => Ok(vm.try_wait()?),
            None => Ok(None),
        }
    }

    /// For somebody who has to stop the VM without this run, if it has been started.
    pub fn vm_process(&self) -> Result<VmProcess> {
        Ok(VmProcess(File::open(self.path.join(VM_LOCK))?))
    }

    /// Stops the VM and waits until its process is gone. The folder stays, with what the VM has written.
    pub fn stop_vm(&mut self) {
        if let Some(vm) = &mut self.vm {
            // Fails if it has already ended.
            let _ = vm.kill();
            let _ = vm.wait();
        }
    }
}

/// The process of a VM. Its lock stays the same, also if another run uses the name of the folder again.
#[derive(Debug)]
pub struct VmProcess(File);

impl VmProcess {
    /// Kills the process if it still runs, and waits until it is gone.
    pub fn kill(&self) -> Result<()> {
        let start = Instant::now();
        loop {
            match self.0.try_lock() {
                Ok(()) => return Ok(()),
                Err(TryLockError::WouldBlock) => {}
                Err(TryLockError::Error(error)) => return Err(error.into()),
            }
            // Empty for a moment after the process has started. The newline shows that the number is
            // complete.
            let mut content = [0; 32];
            let length = self.0.read_at(&mut content, 0)?;
            if let Some(pid) = content
                .get(..length)
                .and_then(|content| str::from_utf8(content).ok()?.strip_suffix('\n'))
                .and_then(|text| text.parse().ok())
                .and_then(Pid::from_raw)
            {
                // Fails if it has just ended, and then the lock is free.
                let _ = kill_process(pid, Signal::KILL);
            }
            ensure!(start.elapsed() < KILL_TIMEOUT, "its VM does not stop");
            sleep(Duration::from_millis(5));
        }
    }
}

impl Drop for Run {
    fn drop(&mut self) {
        self.stop_vm();
        // Without the lock, another start could take the half-deleted folder for a dead run,
        // remove it, and use its name again. This would then delete the folder of a live run.
        //
        // Someone who holds the lock may be suspended. What cannot be deleted now is left to a
        // later start.
        let start = Instant::now();
        if let Some(runs) = self.path.parent()
            && let Ok(_guard) = lock_all(runs, &|| start.elapsed() > LOCK_TIMEOUT)
        {
            let _ = remove_folder(&self.path);
        }
    }
}

/// Stops the VMs of runs whose hotdesk is gone, and deletes their folders.
/// Gives up waiting for others soon after `stopped` returns true.
pub fn remove_dead(runs: &Path, stopped: &dyn Fn() -> bool) -> Result<()> {
    let _guard = lock_all(runs, stopped)?;
    for entry in fs::read_dir(runs)? {
        let entry = entry?;
        if is_run(&entry.file_name()) && entry.file_type()?.is_dir() {
            let path = entry.path();
            remove_if_dead(&path).with_context(|| {
                format!("cannot remove what is left of a run in {}", path.display())
            })?;
        }
    }
    Ok(())
}

/// While this lock is held, no run is created or removed by another process. That is why a
/// folder without a lock in it is dead and not just incomplete.
fn lock_all(runs: &Path, stopped: &dyn Fn() -> bool) -> Result<File> {
    DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(runs)
        .with_context(|| format!("cannot create {}", runs.display()))?;
    let path = runs.join("lock");
    let file = File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .open(&path)
        .with_context(|| format!("cannot open {}", path.display()))?;
    loop {
        match file.try_lock() {
            Ok(()) => return Ok(file),
            Err(TryLockError::WouldBlock) => {
                ensure!(
                    !stopped(),
                    "another hotdesk does not release {}",
                    path.display()
                );
                sleep(Duration::from_millis(5));
            }
            Err(TryLockError::Error(error)) => {
                return Err(error).with_context(|| format!("cannot lock {}", path.display()));
            }
        }
    }
}

/// Uses the first free number. The name is short because sockets in the folder need a short
/// path.
fn new_folder(runs: &Path) -> io::Result<PathBuf> {
    let mut number = 1_u32;
    loop {
        let path = runs.join(number.to_string());
        match DirBuilder::new().mode(0o700).create(&path) {
            Err(error) if error.kind() == ErrorKind::AlreadyExists => number += 1,
            result => return result.map(|()| path),
        }
    }
}

fn is_run(name: &std::ffi::OsStr) -> bool {
    name.to_str()
        .is_some_and(|name| name.parse::<u32>().is_ok())
}

fn remove_if_dead(run: &Path) -> Result<()> {
    // Hold the lock until the folder is gone.
    let _lock = match File::open(run.join(RUN_LOCK)) {
        Ok(file) => match file.try_lock() {
            Ok(()) => Some(file),
            Err(TryLockError::WouldBlock) => return Ok(()),
            Err(TryLockError::Error(error)) => return Err(error.into()),
        },
        Err(error) if error.kind() == ErrorKind::NotFound => None,
        Err(error) => return Err(error.into()),
    };
    stop_vm(&run.join(VM_LOCK))?;
    remove_folder(run)?;
    Ok(())
}

/// Kills the process that holds the lock on this file, if there is one.
fn stop_vm(path: &Path) -> Result<()> {
    match File::open(path) {
        Ok(file) => VmProcess(file).kill(),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error.into()),
    }
}

fn remove_folder(path: &Path) -> io::Result<()> {
    let mut attempts = 0;
    loop {
        match fs::remove_dir_all(path) {
            // A helper process may still have created a file in it.
            Err(error) if error.kind() == ErrorKind::DirectoryNotEmpty && attempts < 10 => {
                attempts += 1;
                sleep(Duration::from_millis(5));
            }
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(()),
            result => return result,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{io::Read, thread};

    fn never() -> bool {
        false
    }

    fn sleeper() -> Command {
        let mut command = Command::new("sleep");
        command.arg("60");
        command
    }

    fn is_running(child: &mut Child) -> bool {
        child.try_wait().unwrap().is_none()
    }

    fn wait_for_end(child: &mut Child) {
        let start = Instant::now();
        while is_running(child) {
            assert!(start.elapsed() < KILL_TIMEOUT, "still running");
            sleep(Duration::from_millis(5));
        }
    }

    /// What is left if hotdesk is killed: the locks that it held are free, and nothing else
    /// was done.
    fn kill_hotdesk(mut run: Run) -> (PathBuf, Option<Child>) {
        let vm = run.vm.take();
        let kept = run.path.with_extension("kept");
        fs::rename(&run.path, &kept).unwrap();
        let path = run.path.clone();
        drop(run);
        fs::rename(kept, &path).unwrap();
        (path, vm)
    }

    /// A process that another test is just starting holds all locks of this process until it
    /// runs its own program. A dead run counts as alive for that moment, so try again.
    fn remove_dead_run(runs: &Path, run: &Path) {
        let start = Instant::now();
        while run.exists() {
            assert!(start.elapsed() < KILL_TIMEOUT, "not removed");
            remove_dead(runs, &never).unwrap();
        }
    }

    #[test]
    fn dropping_a_run_stops_the_vm_and_leaves_nothing() {
        let runs = tempfile::tempdir().unwrap();
        let mut run = Run::create(runs.path(), &never).unwrap();
        let mut output = run.start_vm(&sleeper()).unwrap();
        assert!(run.vm_exit().unwrap().is_none());
        let path = run.path().to_owned();
        run.stop_vm();
        assert!(run.vm_exit().unwrap().is_some());
        assert!(path.exists());
        drop(run);
        assert!(!path.exists());
        // The end of the output shows that no process is left that could write to it.
        assert_eq!(output.read_to_end(&mut Vec::new()).unwrap(), 0);
    }

    #[test]
    fn output_and_result_of_the_vm_are_available() {
        let runs = tempfile::tempdir().unwrap();
        let mut run = Run::create(runs.path(), &never).unwrap();
        let mut command = Command::new("sh");
        command.args(["-c", "echo \"$1\"; echo error >&2; exit 3", "sh", "a  'b'"]);
        let mut output = String::new();
        run.start_vm(&command)
            .unwrap()
            .read_to_string(&mut output)
            .unwrap();
        assert_eq!(output, "a  'b'\nerror\n");
        wait_for_end(run.vm.as_mut().unwrap());
        assert_eq!(run.vm_exit().unwrap().unwrap().code(), Some(3));
    }

    #[test]
    fn live_runs_are_left_alone() {
        let runs = tempfile::tempdir().unwrap();
        let mut run = Run::create(runs.path(), &never).unwrap();
        let _output = run.start_vm(&sleeper()).unwrap();
        remove_dead(runs.path(), &never).unwrap();
        assert!(run.path().join(VM_LOCK).exists());
        assert!(run.vm_exit().unwrap().is_none());

        let other = Run::create(runs.path(), &never).unwrap();
        assert_ne!(run.path(), other.path());
    }

    #[test]
    fn dead_runs_are_removed_with_their_vm() {
        let runs = tempfile::tempdir().unwrap();
        let mut run = Run::create(runs.path(), &never).unwrap();
        let _output = run.start_vm(&sleeper()).unwrap();
        let (path, vm) = kill_hotdesk(run);
        let mut vm = vm.unwrap();
        assert!(is_running(&mut vm));

        remove_dead_run(runs.path(), &path);
        wait_for_end(&mut vm);
    }

    #[test]
    fn a_reused_process_id_is_not_killed() {
        let runs = tempfile::tempdir().unwrap();
        let (path, _) = kill_hotdesk(Run::create(runs.path(), &never).unwrap());
        let mut unrelated = sleeper().spawn().unwrap();
        fs::write(path.join(VM_LOCK), format!("{}\n", unrelated.id())).unwrap();

        remove_dead_run(runs.path(), &path);
        assert!(is_running(&mut unrelated));
        unrelated.kill().unwrap();
        unrelated.wait().unwrap();
    }

    #[test]
    fn incomplete_runs_are_removed_and_other_files_stay() {
        let runs = tempfile::tempdir().unwrap();
        fs::create_dir(runs.path().join("1")).unwrap();
        fs::create_dir(runs.path().join("notes")).unwrap();
        remove_dead(runs.path(), &never).unwrap();
        assert!(!runs.path().join("1").exists());
        assert!(runs.path().join("notes").exists());
    }

    #[test]
    fn an_ending_run_waits_for_the_lock_before_it_deletes_anything() {
        let runs = tempfile::tempdir().unwrap();
        let run = Run::create(runs.path(), &never).unwrap();
        let path = run.path().to_owned();
        let guard = lock_all(runs.path(), &never).unwrap();
        thread::scope(|scope| {
            let ending = scope.spawn(|| drop(run));
            sleep(Duration::from_millis(100));
            assert!(path.join(RUN_LOCK).exists());
            assert!(!ending.is_finished());
            drop(guard);
        });
        assert!(!path.exists());
    }

    #[test]
    fn a_lock_that_is_never_released_does_not_block_the_end() {
        let runs = tempfile::tempdir().unwrap();
        let run = Run::create(runs.path(), &never).unwrap();
        let path = run.path().to_owned();
        let guard = lock_all(runs.path(), &never).unwrap();
        drop(run);
        assert!(path.exists());
        drop(guard);
        remove_dead_run(runs.path(), &path);
    }

    #[test]
    fn runs_that_start_and_end_at_once_do_not_disturb_each_other() {
        let runs = tempfile::tempdir().unwrap();
        thread::scope(|scope| {
            for _ in 0..8 {
                scope.spawn(|| {
                    for _ in 0..50 {
                        remove_dead(runs.path(), &never).unwrap();
                        let run = Run::create(runs.path(), &never).unwrap();
                        let file = run.path().join("file");
                        fs::write(&file, "").unwrap();
                        thread::yield_now();
                        assert!(file.exists());
                    }
                });
            }
        });
    }

    #[test]
    fn waiting_ends_when_asked() {
        let runs = tempfile::tempdir().unwrap();
        let _guard = lock_all(runs.path(), &never).unwrap();
        assert!(Run::create(runs.path(), &|| true).is_err());
        assert!(remove_dead(runs.path(), &|| true).is_err());
    }
}

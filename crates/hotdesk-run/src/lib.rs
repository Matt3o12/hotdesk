//! Folder and VM process of one run, and what is left of earlier ones.
//!
//! Two locks tell what is still alive. They end with the process that holds them, however it
//! ends:
//!
//! - `lock` is held by hotdesk itself. If it is free, the run is dead.
//! - `vm` is held by the VM's process, which also wrote its process ID into it. If hotdesk was
//!   killed, the VM goes on. The process ID is only used while the lock is held: its owner is
//!   alive then, so the ID cannot belong to another process by now.
//!
//! Whoever only wants to know whether somebody holds one of them tries a shared lock. Several can do this at once and
//! never take each other for the owner.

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

use anyhow::{Context, Error, Result, ensure};
use rustix::process::{Pid, Signal, kill_process};

const RUN_LOCK: &str = "lock";
const VM_LOCK: &str = "vm";

/// What a run says about itself. Runs of older versions do not have it.
const DESCRIPTION: &str = "session.json";

/// A file that is not ready
const NEW: &str = "new";

/// Returns what a new run says about itself, given what the others say that are alive.
pub type Describe<'a> = dyn Fn(&[Vec<u8>]) -> Result<Vec<u8>> + 'a;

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
    ///
    /// No other run is created while `describe` works.
    pub fn create(runs: &Path, stopped: &dyn Fn() -> bool, describe: &Describe) -> Result<Self> {
        let guard = lock_all(runs, stopped)?;
        let path = new_folder(runs)
            .with_context(|| format!("cannot create a folder in {}", runs.display()))?;
        // Others only see the file once it is locked, so nobody takes this run for a dead one or is in its way.
        let new = path.join(NEW);
        let lock = File::create_new(&new)?;
        lock.lock()?;
        fs::rename(&new, path.join(RUN_LOCK))?;
        let run = Self {
            path,
            vm: None,
            _lock: lock,
        };
        let described = run.describe(runs, describe);
        // If this has failed, the run needs this lock to delete its folder.
        drop(guard);
        described?;
        Ok(run)
    }

    fn describe(&self, runs: &Path, describe: &Describe) -> Result<()> {
        // If others cannot be read, two may get the same name, which is better than no start.
        let description = describe(&descriptions(runs).runs)?;
        // Others could read a file that is only half written.
        let new = self.path.join(NEW);
        fs::write(&new, description)
            .and_then(|()| fs::rename(&new, self.path.join(DESCRIPTION)))
            .with_context(|| format!("cannot write to {}", self.path.display()))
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
            // Somebody who only looks must not count as the owner, because the process ID could be another one's by now.
            if !is_held(&self.0)? {
                return Ok(());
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    Alive,
    /// hotdesk is gone, but its VM still runs.
    OnlyVm,
    /// Only files are left.
    Dead,
}

/// A run, and what it says about itself, if it does.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Found {
    pub folder: PathBuf,
    pub state: State,
    pub description: Option<Vec<u8>>,
}

/// What was found out about several runs. One that cannot be read does not hide the others.
#[derive(Debug)]
pub struct Seen<T> {
    pub runs: Vec<T>,
    /// What cannot be read, and why
    pub errors: Vec<Error>,
}

/// What all runs say about themselves that are alive. Changes nothing, and nobody has to wait for it.
pub fn descriptions(runs: &Path) -> Seen<Vec<u8>> {
    let Seen { runs, errors } = find(runs);
    let alive = runs.into_iter().filter(|run| run.state == State::Alive);
    Seen {
        runs: alive.filter_map(|run| run.description).collect(),
        errors,
    }
}

/// All runs, also those that are dead. Changes nothing, and nobody has to wait for it.
///
/// While a run is created or deleted, this can be wrong about it. A moment later, it is right.
pub fn find(runs: &Path) -> Seen<Found> {
    look_at_all(runs, look_at)
}

/// Calls `look` for the folder of each run. A run for which it does not find something is just being created or deleted.
fn look_at_all<T>(runs: &Path, look: impl Fn(&Path) -> io::Result<T>) -> Seen<T> {
    let mut seen = Seen {
        runs: Vec::new(),
        errors: Vec::new(),
    };
    let mut add = |path: &Path, result: io::Result<Option<T>>| match result
        .with_context(|| format!("cannot read {}", path.display()))
    {
        Ok(run) => seen.runs.extend(run),
        Err(error) => seen.errors.push(error),
    };
    let entries = match fs::read_dir(runs) {
        Ok(entries) => entries,
        Err(error) => {
            add(runs, if_exists(Err(error)));
            return seen;
        }
    };
    for entry in entries {
        let entry = match entry {
            Ok(entry) => entry,
            Err(error) => {
                add(runs, Err(error));
                continue;
            }
        };
        // Files and links are not from hotdesk.
        if is_run(&entry.file_name()) && entry.file_type().is_ok_and(|kind| kind.is_dir()) {
            let path = entry.path();
            add(&path, if_exists(look(&path)));
        }
    }
    seen
}

/// Fails with "not found" if the run is just being created or deleted.
fn look_at(run: &Path) -> io::Result<Found> {
    // Another run can get the same folder in the meantime. In this order, the first lock is still that of the run before,
    // which is dead, so nobody takes the description for one of a run that is alive. The rest can be from the new one.
    let lock = File::open(run.join(RUN_LOCK))?;
    let vm = if_exists(File::open(run.join(VM_LOCK)))?;
    let description = if_exists(fs::read(run.join(DESCRIPTION)))?;
    let state = if is_held(&lock)? {
        State::Alive
    } else if vm.is_some_and(|vm| is_held(&vm).unwrap_or(false)) {
        State::OnlyVm
    } else {
        State::Dead
    };
    Ok(Found {
        folder: run.to_owned(),
        state,
        description,
    })
}

/// Whether the owner of this lock is alive.
fn is_held(lock: &File) -> io::Result<bool> {
    match lock.try_lock_shared() {
        Ok(()) => Ok(false),
        Err(TryLockError::WouldBlock) => Ok(true),
        Err(TryLockError::Error(error)) => Err(error),
    }
}

fn if_exists<T>(result: io::Result<T>) -> io::Result<Option<T>> {
    match result {
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
        result => result.map(Some),
    }
}

/// Stops the VMs of runs whose hotdesk is gone, and deletes their folders.
/// Gives up waiting for others soon after `stopped` returns true.
pub fn remove_dead(runs: &Path, stopped: &dyn Fn() -> bool) -> Result<()> {
    let _guard = lock_all(runs, stopped)?;
    let mut result = Ok(());
    for entry in fs::read_dir(runs)? {
        let entry = entry?;
        if is_run(&entry.file_name()) && entry.file_type()?.is_dir() {
            let path = entry.path();
            let removed = remove_if_dead(&path).with_context(|| {
                format!("cannot remove what is left of a run in {}", path.display())
            });
            // The others can still be removed.
            result = result.and(removed);
        }
    }
    result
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
    // Nobody else removes it, because the caller holds the lock on all runs.
    if let Some(lock) = if_exists(File::open(run.join(RUN_LOCK)))?
        && is_held(&lock)?
    {
        return Ok(());
    }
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
    use std::{fs::Permissions, io::Read, os::unix::fs::PermissionsExt, thread};

    fn never() -> bool {
        false
    }

    /// Says how many others there are.
    fn count(others: &[Vec<u8>]) -> Result<Vec<u8>> {
        Ok(vec![u8::try_from(others.len())?])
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
        let mut run = Run::create(runs.path(), &never, &count).unwrap();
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
        let mut run = Run::create(runs.path(), &never, &count).unwrap();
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
        let mut run = Run::create(runs.path(), &never, &count).unwrap();
        let _output = run.start_vm(&sleeper()).unwrap();
        remove_dead(runs.path(), &never).unwrap();
        assert!(run.path().join(VM_LOCK).exists());
        assert!(run.vm_exit().unwrap().is_none());

        let other = Run::create(runs.path(), &never, &count).unwrap();
        assert_ne!(run.path(), other.path());
    }

    #[test]
    fn dead_runs_are_removed_with_their_vm() {
        let runs = tempfile::tempdir().unwrap();
        let mut run = Run::create(runs.path(), &never, &count).unwrap();
        let _output = run.start_vm(&sleeper()).unwrap();
        let (path, vm) = kill_hotdesk(run);
        let mut vm = vm.unwrap();
        assert!(is_running(&mut vm));
        let start = Instant::now();
        // See remove_dead_run().
        while find(runs.path()).runs[0].state != State::OnlyVm {
            assert!(start.elapsed() < KILL_TIMEOUT, "still alive");
        }

        remove_dead_run(runs.path(), &path);
        wait_for_end(&mut vm);
    }

    #[test]
    fn a_reused_process_id_is_not_killed() {
        let runs = tempfile::tempdir().unwrap();
        let (path, _) = kill_hotdesk(Run::create(runs.path(), &never, &count).unwrap());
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
        let run = Run::create(runs.path(), &never, &count).unwrap();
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
        let run = Run::create(runs.path(), &never, &count).unwrap();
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
                        let run = Run::create(runs.path(), &never, &count).unwrap();
                        let file = run.path().join("file");
                        fs::write(&file, "").unwrap();
                        thread::yield_now();
                        assert!(file.exists());
                    }
                });
            }
        });
    }

    fn sorted_descriptions(runs: &Path) -> Vec<Vec<u8>> {
        let mut found = descriptions(runs).runs;
        found.sort();
        found
    }

    #[test]
    fn a_run_is_only_described_while_it_is_alive() {
        let runs = tempfile::tempdir().unwrap();
        let missing = runs.path().join("missing");
        assert_eq!(descriptions(&missing).runs.len(), 0);
        assert_eq!(descriptions(&missing).errors.len(), 0);
        assert!(!missing.exists());

        let create = || Run::create(runs.path(), &never, &count).unwrap();
        let first = create();
        let older = create();
        fs::remove_file(older.path().join(DESCRIPTION)).unwrap();
        fs::create_dir(runs.path().join("9")).unwrap();
        let second = create();
        assert_eq!(sorted_descriptions(runs.path()), [[0], [1]]);

        drop(second);
        assert_eq!(sorted_descriptions(runs.path()), [[0]]);
        let (path, _) = kill_hotdesk(first);
        let start = Instant::now();
        // See remove_dead_run().
        while !descriptions(runs.path()).runs.is_empty() {
            assert!(start.elapsed() < KILL_TIMEOUT, "still alive");
        }
        let mut left = find(runs.path()).runs;
        left.retain(|run| run.state == State::Dead);
        let description = Some(vec![0]);
        let state = State::Dead;
        assert!(path.exists());
        let folder = path;
        assert_eq!(
            left,
            [Found {
                folder,
                state,
                description
            }]
        );
    }

    #[test]
    fn what_cannot_be_read_does_not_prevent_a_start() {
        let runs = tempfile::tempdir().unwrap();
        fs::write(runs.path().join("1"), "").unwrap();
        fs::create_dir_all(runs.path().join("2").join(RUN_LOCK).join("x")).unwrap();
        let folder = runs.path().join("3");
        fs::create_dir(&folder).unwrap();
        // With the rights of root, this one is only empty.
        fs::set_permissions(&folder, Permissions::from_mode(0o0)).unwrap();
        fs::create_dir_all(runs.path().join("4").join(DESCRIPTION)).unwrap();
        fs::write(runs.path().join("4").join(RUN_LOCK), "").unwrap();

        let _run = Run::create(runs.path(), &never, &count).unwrap();
        let seen = descriptions(runs.path());
        assert_eq!(seen.runs, [[0]]);
        let errors: Vec<_> = seen.errors.iter().map(ToString::to_string).collect();
        let is_about = |number| {
            let name = runs.path().join(number).display().to_string();
            errors.iter().any(|error| error.ends_with(&name))
        };
        assert!(!is_about("1"), "{errors:?}");
        assert!(is_about("4"), "{errors:?}");
        assert!(errors.len() <= 3, "{errors:?}");

        // Something like this does not keep the rest from being removed, whatever comes first.
        fs::create_dir(runs.path().join("0")).unwrap();
        fs::create_dir(runs.path().join("9")).unwrap();
        let _ = remove_dead(runs.path(), &never);
        assert!(!runs.path().join("0").exists());
        assert!(!runs.path().join("9").exists());
        fs::set_permissions(&folder, Permissions::from_mode(0o700)).unwrap();
    }

    #[test]
    fn a_dead_run_can_be_removed_while_somebody_reads() {
        let runs = tempfile::tempdir().unwrap();
        let (path, _) = kill_hotdesk(Run::create(runs.path(), &never, &count).unwrap());
        fs::write(path.join(VM_LOCK), "").unwrap();
        let readers = [RUN_LOCK, VM_LOCK].map(|lock| File::open(path.join(lock)).unwrap());
        for reader in &readers {
            reader.lock_shared().unwrap();
        }
        remove_dead_run(runs.path(), &path);
    }

    #[test]
    fn reading_does_not_wait_for_others() {
        let runs = tempfile::tempdir().unwrap();
        let _run = Run::create(runs.path(), &never, &count).unwrap();
        let _guard = lock_all(runs.path(), &never).unwrap();
        assert_eq!(sorted_descriptions(runs.path()), [[0]]);
    }

    #[test]
    fn a_run_that_cannot_describe_itself_leaves_nothing() {
        let runs = tempfile::tempdir().unwrap();
        let refuse = |_: &[Vec<u8>]| anyhow::bail!("refused");
        let start = Instant::now();
        let error = Run::create(runs.path(), &never, &refuse).unwrap_err();
        assert_eq!(error.to_string(), "refused");
        assert!(start.elapsed() < LOCK_TIMEOUT);
        assert!(!runs.path().join("1").exists());
    }

    #[test]
    fn runs_that_start_at_once_know_each_other() {
        let runs = tempfile::tempdir().unwrap();
        let create = || Run::create(runs.path(), &never, &count).unwrap();
        let all: Vec<_> = thread::scope(|scope| {
            let threads: Vec<_> = (0..8).map(|_| scope.spawn(create)).collect();
            let runs = threads.into_iter().map(|thread| thread.join().unwrap());
            runs.collect()
        });
        let expected: Vec<_> = (0..8).map(|number| [number]).collect();
        assert_eq!(sorted_descriptions(runs.path()), expected);
        drop(all);
    }

    #[test]
    fn waiting_ends_when_asked() {
        let runs = tempfile::tempdir().unwrap();
        let _guard = lock_all(runs.path(), &never).unwrap();
        assert!(Run::create(runs.path(), &|| true, &count).is_err());
        assert!(remove_dead(runs.path(), &|| true).is_err());
    }
}

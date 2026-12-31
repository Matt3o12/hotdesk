//! Starts and ends real processes that stand in for the VM's.

use std::{
    fs::{self, File, Permissions},
    io::Read,
    os::unix::fs::PermissionsExt,
    path::Path,
    process::{Child, Command},
    thread::{self, sleep},
    time::{Duration, Instant},
};

use crate::{
    IN_USE, KILL_TIMEOUT, Run, STUCK, State, VM_LOCK, end_dead, find, remove_dead,
    tests::{count, kill_hotdesk, never, remove_dead_run, sorted_descriptions, wait_for_state},
    vm_id,
};

fn sleeper() -> Command {
    let mut command = Command::new("sleep");
    command.arg("60");
    command
}

/// Says so when its process ID is written.
fn ready() -> Command {
    let mut command = Command::new("sh");
    command.args(["-c", "echo ready; exec sleep 60"]);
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

#[test]
fn dropping_a_run_stops_the_vm_and_leaves_nothing() {
    let runs = tempfile::tempdir().unwrap();
    let mut run = Run::create(runs.path(), &never, &count).unwrap();
    let mut output = run.start_vm(&sleeper()).unwrap();
    assert!(run.vm_exit().unwrap().is_none());
    let path = run.path().to_owned();
    run.stop_vm().unwrap();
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
fn the_id_of_the_vm_is_known_while_it_runs() {
    let runs = tempfile::tempdir().unwrap();
    let mut run = Run::create(runs.path(), &never, &count).unwrap();
    assert_eq!(vm_id(run.path()), None);
    let mut output = run.start_vm(&ready()).unwrap();
    output.read_exact(&mut [0; 5]).unwrap();
    assert_eq!(vm_id(run.path()), Some(run.vm.as_ref().unwrap().id()));
    run.stop_vm().unwrap();
    assert_eq!(vm_id(run.path()), None);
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
    wait_for_state(runs.path(), State::OnlyVm);

    remove_dead_run(runs.path(), &path);
    wait_for_end(&mut vm);
}

/// A VM that cannot be ended for a while. Nothing can resist a real attempt, so this is a part of it that nobody
/// kills, and that holds the lock like a process that the system cannot end.
fn stuck_vm(seconds: u32) -> Command {
    let mut command = Command::new("sh");
    let script = format!(
        "exec 3<&0; sleep {seconds} <&3 >/dev/null 2>&1 & exec 3<&-; echo ready; exec sleep 60"
    );
    command.args(["-c", &script]);
    command
}

fn start_stuck_vm(runs: &Path, seconds: u32) -> Run {
    let mut run = Run::create(runs, &never, &count).unwrap();
    let mut output = run.start_vm(&stuck_vm(seconds)).unwrap();
    output.read_exact(&mut [0; 6]).unwrap();
    run
}

#[test]
fn a_vm_that_cannot_be_ended_keeps_its_folder_until_it_is_gone() {
    let runs = tempfile::tempdir().unwrap();
    let mut run = start_stuck_vm(runs.path(), 8);
    let path = run.path().to_owned();
    let pid = run.vm.as_ref().unwrap().id();
    let start = Instant::now();
    let error = run.stop_vm().unwrap_err().to_string();
    assert!(error.contains(&format!("process {pid},")), "{error}");
    // Nobody waits for it again.
    let marked = Instant::now();
    assert!(run.vm_process().unwrap().kill(&never).is_err());
    drop(run);
    remove_dead(runs.path(), &never).unwrap();
    assert!(marked.elapsed() < Duration::from_secs(1));
    assert!(path.exists());
    wait_for_state(runs.path(), State::Stuck(pid));
    let other = Run::create(runs.path(), &never, &count).unwrap();
    assert_ne!(other.path(), path);
    assert_eq!(sorted_descriptions(runs.path()), [[0]]);

    // It ends late, but it ends.
    while path.exists() {
        assert!(start.elapsed() < Duration::from_secs(20), "not removed");
        remove_dead(runs.path(), &never).unwrap();
        sleep(Duration::from_millis(50));
    }
    assert!(start.elapsed() > Duration::from_secs(6));
}

#[test]
fn patience_helps_with_a_slow_vm_and_ends_in_a_hurry() {
    let runs = tempfile::tempdir().unwrap();
    let patience = Duration::from_secs(60);
    let mut slow = start_stuck_vm(runs.path(), 8);
    slow.stop_vm_within(patience, &mut || false).unwrap();
    let path = slow.path().to_owned();
    drop(slow);
    assert!(!path.exists());

    let mut stuck = start_stuck_vm(runs.path(), 30);
    let start = Instant::now();
    let mut hurry = || start.elapsed() > Duration::from_secs(1);
    assert!(stuck.stop_vm_within(patience, &mut hurry).is_err());
    assert!(start.elapsed() >= KILL_TIMEOUT);
    assert!(start.elapsed() < Duration::from_secs(20));
}

#[test]
fn only_the_first_start_waits_for_a_vm_that_cannot_be_ended() {
    let runs = tempfile::tempdir().unwrap();
    let (path, vm) = kill_hotdesk(start_stuck_vm(runs.path(), 20));
    wait_for_state(runs.path(), State::OnlyVm);
    let start = Instant::now();
    // Who does not want to wait has not found out anything.
    assert!(remove_dead(runs.path(), &|| true).is_err());
    assert!(start.elapsed() < Duration::from_secs(1));
    assert_eq!(find(runs.path()).runs[0].state, State::OnlyVm);

    let error = remove_dead(runs.path(), &never).unwrap_err();
    assert!(format!("{error:#}").contains("cannot end the VM's process"));
    assert!(start.elapsed() >= KILL_TIMEOUT);
    let start = Instant::now();
    remove_dead(runs.path(), &never).unwrap();
    assert!(start.elapsed() < Duration::from_secs(1));
    assert!(path.exists());
    // Who needs to know that it is gone does not get a wrong answer, and does not wait either.
    let error = format!("{:#}", end_dead(runs.path(), &never).unwrap_err());
    assert!(error.contains("cannot end the VM's process"), "{error}");
    assert!(error.contains(path.to_str().unwrap()), "{error}");
    assert!(start.elapsed() < Duration::from_secs(1));
    vm.unwrap().wait().unwrap();
}

/// Something of the system that uses the disk of a VM, and not the VM's process
fn lock_disk(run: &Path) -> File {
    let disk = File::create(run.join("root.img")).unwrap();
    disk.lock().unwrap();
    disk
}

#[test]
fn a_vm_is_only_gone_when_nothing_uses_its_disk() {
    let runs = tempfile::tempdir().unwrap();
    let mut run = Run::create(runs.path(), &never, &count).unwrap();
    let mut output = run.start_vm(&ready()).unwrap();
    output.read_exact(&mut [0; 6]).unwrap();
    let disk = lock_disk(run.path());
    let start = Instant::now();
    thread::scope(|scope| {
        scope.spawn(|| {
            sleep(Duration::from_millis(300));
            disk.unlock().unwrap();
        });
        run.stop_vm().unwrap();
    });
    assert!(start.elapsed() >= Duration::from_millis(300));

    // It also counts if the VM has ended by itself.
    disk.lock().unwrap();
    let error = run.stop_vm().unwrap_err().to_string();
    assert!(error.contains("still uses the VM's disks"), "{error}");
    let path = run.path().to_owned();
    drop(run);
    wait_for_state(runs.path(), State::InUse);
    // Nobody waits for it again.
    let start = Instant::now();
    remove_dead(runs.path(), &never).unwrap();
    let error = format!("{:#}", end_dead(runs.path(), &never).unwrap_err());
    assert!(error.contains("still uses the VM's disks"), "{error}");
    assert!(error.contains(path.to_str().unwrap()), "{error}");
    assert!(start.elapsed() < Duration::from_secs(1));
    assert!(path.exists());

    // By now, another program can have the process ID.
    let mut unrelated = sleeper().spawn().unwrap();
    let text = format!("{}\n{IN_USE}", unrelated.id());
    fs::write(path.join(VM_LOCK), text).unwrap();
    wait_for_state(runs.path(), State::InUse);
    disk.unlock().unwrap();
    wait_for_state(runs.path(), State::Dead);
    remove_dead_run(runs.path(), &path);
    assert!(is_running(&mut unrelated));
    unrelated.kill().unwrap();
    unrelated.wait().unwrap();
}

#[test]
fn disks_that_nobody_can_look_at_count_as_used() {
    let runs = tempfile::tempdir().unwrap();
    let mut run = Run::create(runs.path(), &never, &count).unwrap();
    let mut output = run.start_vm(&ready()).unwrap();
    output.read_exact(&mut [0; 6]).unwrap();
    let disk = run.path().join("root.img");
    fs::write(&disk, "").unwrap();
    fs::set_permissions(&disk, Permissions::from_mode(0o000)).unwrap();
    if File::open(&disk).is_ok() {
        // Root can look at everything.
        return;
    }
    let error = run.stop_vm().unwrap_err().to_string();
    assert!(error.contains("cannot find out"), "{error}");
    assert!(error.contains("ermission denied"), "{error}");
    fs::set_permissions(&disk, Permissions::from_mode(0o600)).unwrap();
    run.stop_vm().unwrap();
}

#[test]
fn what_a_dead_run_left_stays_as_long_as_its_disk_is_used() {
    let runs = tempfile::tempdir().unwrap();
    let mut run = Run::create(runs.path(), &never, &count).unwrap();
    let _output = run.start_vm(&sleeper()).unwrap();
    let disk = lock_disk(run.path());
    let (path, vm) = kill_hotdesk(run);
    wait_for_state(runs.path(), State::OnlyVm);
    thread::scope(|scope| {
        let removing = scope.spawn(|| remove_dead_run(runs.path(), &path));
        wait_for_end(&mut vm.unwrap());
        sleep(Duration::from_millis(300));
        assert!(!removing.is_finished());
        assert!(path.join("root.img").exists());
        disk.unlock().unwrap();
    });
    assert!(!path.exists());
}

#[test]
fn a_stuck_process_counts_without_its_lock() {
    let runs = tempfile::tempdir().unwrap();
    let (path, _) = kill_hotdesk(Run::create(runs.path(), &never, &count).unwrap());
    let mut process = sleeper().spawn().unwrap();
    let pid = process.id();
    fs::write(path.join(VM_LOCK), format!("{pid}\n{STUCK}")).unwrap();
    for _ in 0..10 {
        remove_dead(runs.path(), &never).unwrap();
    }
    assert!(path.exists());
    assert!(is_running(&mut process));
    process.kill().unwrap();
    process.wait().unwrap();
    remove_dead_run(runs.path(), &path);
}

#[test]
fn a_vm_ends_even_if_its_folder_was_deleted() {
    let runs = tempfile::tempdir().unwrap();
    let mut run = Run::create(runs.path(), &never, &count).unwrap();
    let mut output = run.start_vm(&sleeper()).unwrap();
    fs::remove_dir_all(run.path()).unwrap();
    drop(run);
    assert_eq!(output.read_to_end(&mut Vec::new()).unwrap(), 0);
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

//! Measures processes of this test that stand for VMs.

use std::{
    env,
    fs::{self, File},
    hint::black_box,
    io::{BufRead, BufReader, Read, stdin},
    path::Path,
    process::{Child, Command, Stdio},
    thread,
    time::{Duration, Instant},
};

use crate::{Usage, Vm, measure};

/// Of the busy process, in bytes
const MEMORY: u64 = 100 << 20;

/// How these processes are called on a Mac
const PROGRAM: &str = "com.apple.Virtualization.VirtualMachine";

struct Stand(Child);

impl Drop for Stand {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// Has this file open, until the test ends.
fn start(program: &Path, task: &str, disk: &Path) -> Stand {
    let mut process = Command::new(program)
        .args(["--exact", "integration::stands_for_a_vm"])
        .args(["--ignored", "--nocapture"])
        .env("TEST_TASK", task)
        .env("TEST_DISK", disk)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let output = process.stdout.take().unwrap();
    let stand = Stand(process);
    let mut lines = BufReader::new(output).lines();
    assert!(lines.any(|line| line.unwrap() == "ready"));
    stand
}

#[test]
#[ignore = "only another test runs it, in a process of its own"]
fn stands_for_a_vm() {
    let _disk = File::open(env::var_os("TEST_DISK").unwrap()).unwrap();
    if env::var("TEST_TASK").unwrap() == "busy" {
        let memory = vec![1_u8; usize::try_from(MEMORY).unwrap()];
        thread::spawn(move || {
            loop {
                black_box(&memory);
            }
        });
    }
    println!("\nready");
    // Also ends if the test is gone.
    let _ = stdin().read(&mut [0]);
}

#[test]
fn processes_are_measured_and_not_mixed_up() {
    let folder = tempfile::tempdir().unwrap();
    let program = folder.path().join(PROGRAM);
    fs::copy(env::current_exe().unwrap(), &program).unwrap();
    let disks = ["idle", "busy", "none"].map(|name| folder.path().join(name));
    for disk in &disks {
        File::create(disk).unwrap();
    }
    let [idle, busy, _] = &disks;
    let stands = [start(&program, "idle", idle), start(&program, "busy", busy)];
    let mut ids = stands.iter().map(|stand| stand.0.id());
    let vms = disks.map(|disk| Vm {
        process: ids.next(),
        disk,
    });

    // On a busy computer, the process may have to wait for a moment.
    let begin = Instant::now();
    let (idle, busy) = loop {
        let [idle, busy, none] = measure(&vms).try_into().unwrap();
        assert_eq!(none, Usage::default());
        if busy.cpu.unwrap() > 10.0 || begin.elapsed() > Duration::from_secs(20) {
            break (idle, busy);
        }
    };
    assert!(busy.cpu.unwrap() > 10.0, "{busy:?}");
    assert!(idle.cpu.unwrap() < busy.cpu.unwrap(), "{idle:?} {busy:?}");
    assert!(busy.memory.unwrap() >= MEMORY, "{busy:?}");
    assert!(idle.memory.unwrap() < MEMORY, "{idle:?}");

    drop(stands);
    assert_eq!(measure(&vms), [Usage::default(); 3]);
}

#[test]
fn without_vms_there_is_nothing_to_measure() {
    assert_eq!(measure(&[]), []);
}

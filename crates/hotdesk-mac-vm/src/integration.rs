//! Starts this test program again, because what is tested ends the whole process.

use std::{
    env,
    fs::File,
    io::{BufRead, BufReader},
    os::unix::process::ExitStatusExt,
    path::Path,
    process::{Command, Stdio},
    thread::{sleep, spawn},
    time::Duration,
};

use rustix::process::Signal;

use crate::{owner::end_with, run::end_on_panic};

#[test]
#[ignore = "only a part of the next test"]
fn a_thread_fails() {
    end_on_panic();
    spawn(|| panic!("for a test"));
    sleep(Duration::from_secs(60));
}

#[test]
fn a_panic_in_any_thread_ends_the_process() {
    let mut command = Command::new(env::current_exe().unwrap());
    command.args(["--exact", "integration::a_thread_fails", "--ignored"]);
    let output = command.arg("--nocapture").output().unwrap();
    assert_eq!(output.status.signal(), Some(Signal::ABORT.as_raw()));
    let errors = String::from_utf8(output.stderr).unwrap();
    assert!(errors.contains("the helper that runs the VM has failed"));
    assert!(errors.contains("for a test"), "{errors}");
}

#[test]
#[ignore = "only another test runs it, in a process of its own"]
fn lives_as_long_as_the_owner() {
    end_with(Path::new(&env::var_os("TEST_LOCK").unwrap())).unwrap();
    println!("\nready");
    sleep(Duration::from_secs(60));
}

#[test]
fn the_end_does_not_look_like_a_crash() {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("lock");
    let owner = File::create(&path).unwrap();
    // Whether something is faster than the signal is a matter of luck.
    for _ in 0..20 {
        owner.lock().unwrap();
        let mut process = Command::new(env::current_exe().unwrap())
            .args(["--exact", "integration::lives_as_long_as_the_owner"])
            .args(["--ignored", "--nocapture"])
            .env("TEST_LOCK", &path)
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut lines = BufReader::new(process.stdout.take().unwrap()).lines();
        assert!(lines.any(|line| line.unwrap() == "ready"));
        owner.unlock().unwrap();
        let status = process.wait().unwrap();
        assert_eq!(status.signal(), Some(Signal::KILL.as_raw()));
    }
}

//! Starts this test program again, because what is tested ends the whole process.

use std::{
    env,
    os::unix::process::ExitStatusExt,
    process::Command,
    thread::{sleep, spawn},
    time::Duration,
};

use rustix::process::Signal;

use crate::run::end_on_panic;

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

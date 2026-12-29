//! Uses the real framework, but starts no VM. This test program has no entitlement for that.

use std::{env, os::unix::process::ExitStatusExt, process::Command};

use objc2_foundation::{NSArray, NSString};

use crate::{
    check,
    queue::{end_on_unwind, on_new_queue},
};

#[test]
fn a_missing_entitlement_is_named() {
    let error = check().unwrap_err().to_string();
    assert!(
        error.contains("com.apple.security.virtualization"),
        "{error}"
    );
}

#[test]
#[ignore = "only another test runs it, in a process of its own"]
fn the_framework_throws() {
    on_new_queue(|_| {
        // There is none at this place.
        let _ = NSArray::<NSString>::new().objectAtIndex(5);
    });
}

#[test]
#[ignore = "only another test runs it, in a process of its own"]
fn a_callback_panics() {
    // Without this, the panic would only end the test.
    end_on_unwind(|| panic!("on purpose"));
}

#[test]
#[ignore = "only another test runs it, in a process of its own"]
fn work_on_the_queue_panics() {
    on_new_queue(|_| panic!("on purpose"));
}

#[test]
fn an_exception_ends_the_process_with_its_reason() {
    let errors = aborted("the_framework_throws");
    assert!(errors.contains("Apple's framework has failed"), "{errors}");
    assert!(errors.contains("beyond bounds"), "{errors}");
}

#[test]
fn a_panic_ends_the_process_with_its_reason() {
    for test in ["a_callback_panics", "work_on_the_queue_panics"] {
        let errors = aborted(test);
        assert!(errors.contains("on purpose"), "{errors}");
    }
}

/// Runs a test in a process of its own, and returns the errors that it writes until it aborts.
fn aborted(test: &str) -> String {
    let mut command = Command::new(env::current_exe().unwrap());
    let test = format!("integration::{test}");
    command.args(["--exact", &test, "--ignored", "--nocapture"]);
    let output = command.output().unwrap();
    // The number of SIGABRT
    assert_eq!(output.status.signal(), Some(6));
    String::from_utf8(output.stderr).unwrap()
}

//! Runs small programs that every system has.

use std::{path::Path, process::Command, time::Duration};

use crate::{check_program, output_within};

#[test]
fn a_program_has_to_run() {
    let check = |name: &str| check_program(Path::new(name));
    let error = check("/missing/program").unwrap_err().to_string();
    assert_eq!(error, "cannot run /missing/program");
    // It fails with every argument.
    assert!(check("false").is_err());
    assert!(check("true").is_ok());
}

#[test]
fn a_program_that_does_not_end_is_given_up() {
    let script = |script| {
        let mut command = Command::new("sh");
        command.args(["-c", script]);
        output_within(&mut command, Duration::from_millis(300))
    };
    assert_eq!(script("echo error >&2").unwrap().stderr, b"error\n");
    let error = script("exec sleep 60").unwrap_err().to_string();
    assert!(error.contains("did not end within"), "{error}");
    // The process that is left keeps the output open.
    assert!(script("sleep 5 & exec sleep 60").is_err());
}

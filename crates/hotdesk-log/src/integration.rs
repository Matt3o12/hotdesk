use std::{env, fs, path::Path, process::Command};

use hotdesk_log_files::list;
use tempfile::tempdir;
use tracing::{debug, info};

/// Tells this test program to be one of those that write.
const WRITER: &str = "HOTDESK_TEST_WRITER";

const PANIC: &str = "HOTDESK_TEST_PANIC";

const COUNT: usize = 2000;

/// The part of the test that runs in other processes. By itself, it does nothing.
#[test]
fn writer() {
    let Some(file) = env::var_os(WRITER) else {
        return;
    };
    super::start_in_background().unwrap();
    super::join_session(file.to_str().unwrap());
    let filler = "x".repeat(300);
    for number in 0..COUNT {
        info!("message {number} {filler}");
        debug!("not wanted");
    }
}

/// The same for the test of a panic
#[test]
fn panicking() {
    if env::var_os(PANIC).is_some() {
        super::start_in_background().unwrap();
        panic!("the text");
    }
}

#[test]
fn the_place_of_a_panic_is_logged_but_not_its_text() {
    let root = tempdir().unwrap();
    let output = Command::new(env::current_exe().unwrap())
        .args(["--exact", "integration::panicking", "--nocapture"])
        .env(PANIC, "1")
        .env(super::FOLDER, root.path())
        .env_remove(super::FILES)
        .env_remove("HOTDESK_STDERR_LOG")
        .output()
        .unwrap();
    assert!(!output.status.success());
    let errors = String::from_utf8(output.stderr).unwrap();
    assert!(errors.contains("the text") && errors.contains("hotdesk: error: "));
    let [file] = &list(root.path()).unwrap()[..] else {
        panic!("not one file");
    };
    let text = fs::read_to_string(&file.path).unwrap();
    assert!(text.contains(" ERROR ") && text.contains("integration.rs:"));
    assert_eq!(
        (text.lines().count(), text.contains("the text")),
        (1, false)
    );
}

#[test]
fn several_processes_write_whole_lines_to_the_same_file() {
    let root = tempdir().unwrap();
    let (path, _) = hotdesk_log_files::create(root.path(), "a", Path::new("/a")).unwrap();
    let start = |_| {
        Command::new(env::current_exe().unwrap())
            .args(["--exact", "integration::writer"])
            .env(WRITER, path.file_name().unwrap())
            .env(super::FOLDER, root.path())
            .env_remove(super::FILES)
            .env_remove("HOTDESK_STDERR_LOG")
            .stdout(std::process::Stdio::null())
            .spawn()
            .unwrap()
    };
    let writers: Vec<_> = (0..8).map(start).collect();
    for mut writer in writers {
        assert!(writer.wait().unwrap().success());
    }
    let text = fs::read_to_string(&path).unwrap();
    let mut lines = text.lines();
    assert!(lines.next().unwrap().ends_with("the project is /a"));
    assert_eq!(lines.clone().count(), 8 * COUNT);
    for line in lines {
        let is_whole = line.contains(" INFO ") && line.ends_with(&"x".repeat(300));
        assert!(is_whole && line.matches("message").count() == 1, "{line}");
    }
    // Everything was about the session.
    assert_eq!(list(root.path()).unwrap().len(), 1);
}

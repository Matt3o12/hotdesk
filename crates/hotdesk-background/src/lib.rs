//! Starts programs that go on after hotdesk, such as an update.

use std::{
    os::unix::process::CommandExt,
    process::{Command, Stdio},
    thread,
};

use anyhow::{Context, Result};
use tracing::info;

/// Starts a program that has nothing to do with the terminal, and goes on after the session. It can write to the log.
pub fn run_in_background(mut command: Command) -> Result<()> {
    hotdesk_log::pass_on(&mut command);
    let program = command.get_program().display().to_string();
    info!("starting {program} in the background");
    let mut child = command
        .current_dir("/")
        .process_group(0)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .with_context(|| format!("cannot run {program}"))?;
    // Only for a session that takes longer. Nobody waits for this thread.
    thread::spawn(move || child.wait());
    Ok(())
}

/// Runs a real program, because this is about processes. Needs `sh` and `sleep`.
#[cfg(test)]
mod integration {
    use super::*;
    use std::{fs, thread::sleep, time::Duration};

    #[test]
    fn nobody_waits_for_a_program_in_the_background() {
        let folder = tempfile::tempdir().unwrap();
        let (go_on, done) = (folder.path().join("go-on"), folder.path().join("done"));
        let script = r#"until [ -e "$1" ]; do [ -d "$2" ] || exit; sleep 0.01; done; : > "$3""#;
        let mut command = Command::new("sh");
        command
            .args(["-c", script, "sh"])
            .args([&go_on, folder.path(), &done]);
        // It only ends after this has returned.
        run_in_background(command).unwrap();
        assert!(!done.exists());
        fs::write(go_on, "").unwrap();
        for _ in 0..1000 {
            if done.exists() {
                return;
            }
            sleep(Duration::from_millis(10));
        }
        panic!("the program did not run");
    }
}

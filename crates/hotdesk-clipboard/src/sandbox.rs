//! Limits what a broken image can do if it takes over the program that decodes it.

use std::{env, ffi::OsString, os::unix::process::CommandExt, path::Path, process::Command};

use anyhow::Error;

/// The argument of the program that runs inside
pub const INSIDE: &str = "--unprotected";

/// It can still read everything that the user can, such as the home folder, because the files to copy can be anywhere.
/// But it has no way to send that somewhere, apart from its copy. Other services of the system stay available, because
/// the pasteboard and the decoders are such services.
const PROFILE: &str = r#"
    (version 1)
    (allow default)
    (deny network*)
    (deny process-fork)
    (deny process-exec*)
    (allow process-exec* (literal (param "PROGRAM")))
    (deny signal)
    (deny appleevent-send)
    (deny lsopen)
    (deny job-creation)
    (deny file-write*)
    (allow file-write* (subpath (param "FOLDER")))
"#;

/// Only this program can run in it, whose path must not contain links.
fn command(program: &Path, folder: &Path) -> Command {
    let mut command = Command::new("/usr/bin/sandbox-exec");
    for (name, path) in [("PROGRAM=", program), ("FOLDER=", folder)] {
        let mut parameter = OsString::from(name);
        parameter.push(path);
        command.arg("-D").arg(parameter);
    }
    command.args(["-p", PROFILE]).arg(program);
    command
}

/// Runs this program again in the sandbox, in the same process. Only returns if that fails.
pub fn enter(options: &[OsString], folder: &Path) -> Error {
    let program = match env::current_exe().and_then(|program| program.canonicalize()) {
        Ok(program) => program,
        Err(error) => return error.into(),
    };
    let mut command = command(&program, folder);
    command.arg(INSIDE).args(options).arg(folder);
    Error::new(command.exec()).context("cannot run sandbox-exec")
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn what_the_program_cannot_do() {
        let folder = TempDir::new().unwrap();
        let root = folder.path().canonicalize().unwrap();
        let inside = root.join("inside");
        std::fs::create_dir(&inside).unwrap();
        let can = |script: &str| {
            let mut command = command(Path::new("/bin/bash"), &inside);
            command.args(["-c", script]).current_dir(&inside);
            command.output().unwrap().status.success()
        };
        if !can("true") {
            // The tests run in a sandbox themselves.
            return;
        }
        assert!(can("echo > file"));
        assert!(!can("echo > ../file"));
        assert!(!can("true & wait $!"));
        assert!(!can("exec /usr/bin/true"));
        assert!(!can("kill -0 $PPID"));
    }
}

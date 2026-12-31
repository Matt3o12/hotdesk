use std::{
    env,
    io::Read,
    path::{Path, PathBuf},
    process::{Child, Command, ExitStatus, Stdio},
    sync::mpsc::{Receiver, channel},
    thread,
    time::Duration,
};

use anyhow::{Context, Result, bail};

/// Git's status if a setting does not exist.
const NOT_FOUND: i32 = 1;

/// Usually Git needs some milliseconds. But its configuration can include a file that never ends,
/// or never begins.
const TIMEOUT: Duration = Duration::from_secs(5);

/// More than the list of files in any repository. A small commit can claim to have endlessly many.
const MAX_OUTPUT: u64 = 256 << 20;

/// Reads Git's configuration and its list of files on the host.
///
/// An agent may have changed the configuration of a repository, and much in it names programs
/// that Git runs. That is why nothing else is offered, except for what [`crate::Commit`] does. `git config` only reads: it looks at
/// no files of the project, has no hooks, and cannot be replaced by an alias. Its pager is off.
/// The same holds for `git ls-files`, except for one program that would watch the files.
#[derive(Debug, Clone)]
pub struct Git {
    program: PathBuf,
}

/// A question that Git is answering. Several can be open at once.
#[derive(Debug)]
pub struct Answer {
    git: Child,
    /// What Git writes, and its errors
    output: Receiver<Option<(Vec<u8>, Vec<u8>)>>,
}

impl Git {
    pub fn new(program: PathBuf) -> Self {
        Self { program }
    }

    /// Asks from within a folder, like the user would do there.
    pub fn config_in(&self, folder: &Path, arguments: &[&str]) -> Result<Answer> {
        let mut command = self.command();
        command.arg("-C").arg(folder);
        ask(command, arguments)
    }

    /// Asks for a Git folder, without searching for one.
    pub fn config_of(&self, git_dir: &Path, arguments: &[&str]) -> Result<Answer> {
        let mut command = self.command();
        command.args(["-C", "/", "--git-dir"]).arg(git_dir);
        ask(command, arguments)
    }

    /// Asks for the content of a single file, and nothing that it includes.
    pub fn config_file(&self, path: &Path, arguments: &[&str]) -> Result<Answer> {
        let mut command = self.command();
        command
            .args(["-C", "/", "config", "--null", "--file"])
            .arg(path);
        spawn(command, arguments)
    }

    /// The files that Git knows in a worktree, relative to it. They may be deleted, and a submodule
    /// counts as a file. Several stages of a conflict give the same file more than once.
    pub fn files_in(&self, worktree: &Path) -> Result<Answer> {
        let mut command = self.command();
        command
            .args([
                "-c",
                "core.fsmonitor=false",
                "-c",
                "core.hooksPath=/dev/null",
            ])
            .arg("-C")
            .arg(worktree)
            .args(["ls-files", "--cached", "-z"]);
        spawn(command, &[])
    }

    pub(crate) fn command(&self) -> Command {
        let mut command = Command::new(&self.program);
        // They could refer to another repository. Those that choose the configuration may stay.
        for (name, _) in env::vars_os() {
            let text = name.to_string_lossy();
            if text.starts_with("GIT_") && !text.starts_with("GIT_CONFIG") {
                command.env_remove(name);
            }
        }
        command
            .env("GIT_OPTIONAL_LOCKS", "0")
            .env("GIT_NO_LAZY_FETCH", "1")
            .arg("--no-pager");
        command
    }
}

fn ask(mut command: Command, arguments: &[&str]) -> Result<Answer> {
    command.args(["config", "--null"]);
    spawn(command, arguments)
}

fn spawn(mut command: Command, arguments: &[&str]) -> Result<Answer> {
    run(command.args(arguments))
}

pub fn run(command: &mut Command) -> Result<Answer> {
    run_with(command, MAX_OUTPUT)
}

fn run_with(command: &mut Command, max: u64) -> Result<Answer> {
    let mut git = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .with_context(|| format!("cannot run {}", command.get_program().display()))?;
    let (mut stdout, mut stderr) = (git.stdout.take(), git.stderr.take());
    let (sender, output) = channel();
    // Ends with Git, because that closes the other ends.
    thread::spawn(move || {
        let (mut text, mut errors) = (Vec::new(), Vec::new());
        // Without the rest, Git's status still tells whether something went wrong.
        let _ = stdout
            .as_mut()
            .map(|pipe| pipe.take(max + 1).read_to_end(&mut text));
        if text.len() as u64 > max {
            let _ = sender.send(None);
            return;
        }
        let _ = stderr.as_mut().map(|pipe| pipe.read_to_end(&mut errors));
        let _ = sender.send(Some((text, errors)));
    });
    Ok(Answer { git, output })
}

impl Answer {
    fn wait(&mut self) -> Result<(ExitStatus, Vec<u8>, String)> {
        let (text, errors) = self
            .output
            .recv_timeout(TIMEOUT)
            .context("Git does not finish reading")?
            .context("Git has found too much")?;
        let errors = String::from_utf8_lossy(&errors).trim().to_owned();
        Ok((self.git.wait()?, text, errors))
    }

    /// Everything that Git has written, or the first line of its message if it has failed.
    pub(crate) fn output(mut self) -> Result<std::result::Result<Vec<u8>, String>> {
        let (status, text, errors) = self.wait()?;
        let reason = || errors.lines().next().unwrap_or_default().to_owned();
        Ok(status.success().then_some(text).ok_or_else(reason))
    }

    /// The values, or none if nothing is set.
    pub fn values(mut self) -> Result<Vec<Vec<u8>>> {
        let (status, text, errors) = self.wait()?;
        if status.code() == Some(NOT_FOUND) {
            return Ok(Vec::new());
        }
        if !status.success() {
            bail!("Git cannot read the repository: {errors}");
        }
        let mut values: Vec<_> = text.split(|b| *b == 0).map(<[u8]>::to_vec).collect();
        // Each value ends with a zero.
        values.pop();
        Ok(values)
    }

    /// The value that counts, if there is one.
    pub fn value(self) -> Result<Option<Vec<u8>>> {
        Ok(self.values()?.pop())
    }
}

impl Drop for Answer {
    fn drop(&mut self) {
        // Fails if Git has already ended.
        let _ = self.git.kill();
        let _ = self.git.wait();
    }
}

/// These run a shell in place of Git.
#[cfg(test)]
mod integration {
    use super::*;
    use std::time::Instant;

    #[test]
    fn output_is_used_completely_or_not_at_all() {
        let answer = |max| {
            let mut command = Command::new("sh");
            run_with(command.args(["-c", "printf 12345"]), max)
        };
        assert_eq!(answer(5).unwrap().output().unwrap().unwrap(), b"12345");
        assert!(answer(4).unwrap().output().is_err());
        assert!(answer(4).unwrap().values().is_err());
    }

    #[test]
    fn a_git_that_never_ends_is_given_up() {
        let mut command = Command::new("sh");
        command.args(["-c", "exec sleep 60"]);
        let start = Instant::now();
        let error = ask(command, &[]).unwrap().value().unwrap_err().to_string();
        assert!(error.contains("does not finish"), "{error}");
        assert!(start.elapsed() < Duration::from_secs(30));
    }
}

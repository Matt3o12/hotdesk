//! The programs that take part in a paste.

use std::{
    ffi::OsStr,
    fs::{self, File},
    io::{self, Read, Write},
    os::{fd::AsFd, unix::process::CommandExt},
    path::PathBuf,
    process::{Child, ChildStdin, ChildStdout, Command, Stdio},
    sync::mpsc::{Sender, channel},
    thread::spawn,
    time::Instant,
};

use anyhow::{Context, Result};
use hotdesk_input::{Wait, Waiter};

use crate::{
    Run,
    delivery::{Job, Line, Programs},
};

/// More than a program sends as an answer
const MAX_ANSWER: usize = 1 << 20;

/// See [`crate::Setup`].
pub struct Processes {
    pub clipboard: PathBuf,
    pub run: Box<Run>,
}

impl Programs for Processes {
    type Job = Process;

    fn copy(&self, folder: PathBuf) -> Result<Process> {
        let mut command = Command::new(&self.clipboard);
        command.arg(&folder);
        Process::start(command, None, Some(folder))
    }

    fn send(&self, script: &OsStr, content: File) -> Result<Process> {
        Process::start((self.run)(script), Some(content), None)
    }
}

/// A program whose output matters. Dropping this ends it, without waiting.
pub struct Process {
    /// Always there until this is dropped
    child: Option<Child>,
    output: Option<ChildStdout>,
    text: Vec<u8>,
    /// For [`Job::say`]
    stdin: Option<ChildStdin>,
    /// Another thread writes the content, and closes the input when this is gone.
    content: Option<Sender<()>>,
    /// Deleted at the end
    folder: Option<PathBuf>,
}

impl Process {
    /// The input stays open, after the content if there is one.
    pub fn start(
        mut command: Command,
        content: Option<File>,
        folder: Option<PathBuf>,
    ) -> Result<Self> {
        let mut child = command
            // Signals of the terminal should not reach it.
            .process_group(0)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .inspect_err(|_| {
                let _ = folder.as_ref().map(fs::remove_dir_all);
            })?;
        let mut job = Self {
            output: child.stdout.take(),
            stdin: child.stdin.take(),
            child: Some(child),
            text: Vec::new(),
            content: None,
            folder,
        };
        if let Some(mut content) = content
            && let Some(mut stdin) = job.stdin.take()
        {
            let (sender, is_closed) = channel::<()>();
            job.content = Some(sender);
            spawn(move || {
                // It fails if the program has ended, which shows in its output.
                let _ = io::copy(&mut content, &mut stdin);
                let _ = is_closed.recv();
            });
        }
        Ok(job)
    }
}

impl Job for Process {
    fn say(&mut self, line: &str) -> Result<()> {
        let stdin = self.stdin.as_mut().context("the input is closed")?;
        Ok(writeln!(stdin, "{line}")?)
    }

    fn close_input(&mut self) {
        self.stdin = None;
        self.content = None;
    }

    fn ignore_output(&mut self) {
        self.output = None;
    }

    fn line(&mut self, deadline: Instant, waiter: &mut impl Waiter) -> Line {
        // How much of the text has no end of a line
        let mut searched = 0;
        loop {
            // Also while there is always something to read, because the VM must not be able to block the keyboard.
            if Instant::now() >= deadline {
                return Line::Late;
            }
            let mut new = self.text.iter().enumerate().skip(searched);
            if let Some((end, _)) = new.find(|(_, byte)| **byte == b'\n') {
                let rest = self.text.split_off(end + 1);
                return Line::Text(std::mem::replace(&mut self.text, rest));
            }
            searched = self.text.len();
            let Some(output) = &mut self.output else {
                return Line::End;
            };
            match waiter.wait(output.as_fd(), deadline) {
                Wait::Ready => {}
                Wait::Late => return Line::Late,
                Wait::Cancel => return Line::Cancel,
                Wait::Stop => return Line::Stop,
            }
            let mut buffer = [0; 4096];
            match output.read(&mut buffer) {
                Ok(count) if count > 0 && self.text.len() < MAX_ANSWER => {
                    self.text.extend(buffer.iter().take(count));
                }
                _ => return Line::End,
            }
        }
    }
}

impl Drop for Process {
    fn drop(&mut self) {
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            // Even a killed program can take a while if it waits for a file from the network.
            spawn(move || child.wait());
        }
        if let Some(folder) = &self.folder {
            let _ = fs::remove_dir_all(folder);
        }
    }
}

//! Opens files of the VM in the user's editor on the host.
//!
//! Each terminal has a socket of its own, on which the editor in the VM asks for a file. Everything that comes from there
//! can come from an agent. So the user decides about each file, and the editor only gets a copy, which no VM can see.

mod choice;
mod copy;
mod editor;
#[cfg(test)]
mod integration;
mod requests;

use std::{
    fs,
    io::pipe,
    os::unix::net::UnixListener,
    path::{Path, PathBuf},
    process::Child,
    sync::{Arc, atomic::AtomicBool, mpsc::channel},
    thread::spawn,
    time::Duration,
};

use anyhow::{Context, Result};
use hotdesk_input::Requests;

use crate::{choice::Chooser, requests::Desk};

pub struct Setup {
    /// For a shell, like that of Git
    pub command: String,
    /// For the copies. No VM can see it. What cannot be sent back stays there.
    pub folder: PathBuf,
    /// Where to listen. Only the user can open its folder.
    pub socket: PathBuf,
    pub shortcut: Option<Shortcut>,
    /// How long a dialog is there before keys count
    pub delay: Duration,
}

/// The key with which an agent opens an editor for the prompt
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Shortcut {
    /// How the user knows the agent
    pub agent: &'static str,
    /// Its letter, together with Ctrl
    pub key: char,
    /// Of the file that the agent opens then
    pub extension: &'static str,
    /// The name of the copy, without the extension
    pub name: &'static str,
}

/// The editor for one terminal
pub struct Editor {
    desk: Arc<Desk>,
    socket: PathBuf,
    /// Whatever connects the VM with the socket
    connection: Option<Child>,
}

impl Editor {
    /// Accepts requests from now on. They wait until somebody uses the second part of the result.
    pub fn listen(setup: Setup) -> Result<(Self, Requests)> {
        let Setup {
            command,
            folder,
            socket,
            shortcut,
            delay,
        } = setup;
        let listener = UnixListener::bind(&socket).context("cannot accept requests")?;
        let (arrived, arrive) = pipe()?;
        let (jobs, waiting) = channel();
        let in_use = Arc::new(AtomicBool::new(false));
        let desk = Arc::new(Desk::new(folder, Arc::clone(&in_use)));
        let for_thread = Arc::clone(&desk);
        spawn(move || requests::listen(&for_thread, &listener, &jobs, &arrive));
        let mut chooser = Chooser::new(shortcut, delay);
        let requests = Requests {
            arrived,
            key: shortcut.map(|shortcut| shortcut.key),
            in_use,
            react: Box::new(move |keyboard, pressed| {
                chooser.react(&waiting, keyboard, pressed, &mut |file, empty| {
                    editor::run(&command, file, empty)
                })
            }),
        };
        let editor = Self {
            desk,
            socket,
            connection: None,
        };
        Ok((editor, requests))
    }

    /// The process belongs to the editor from now on.
    pub fn connect(&mut self, connection: Child) {
        self.connection = Some(connection);
    }

    /// Once nobody uses the terminal for the VM any more. Returns the files that the user has changed, and that could not
    /// be sent back.
    pub fn finish(mut self) -> Vec<PathBuf> {
        self.desk.wait();
        self.disconnect();
        self.desk.wait();
        self.desk.kept()
    }

    fn disconnect(&mut self) {
        if let Some(mut connection) = self.connection.take() {
            let _ = connection.kill();
            let _ = connection.wait();
        }
        let _ = fs::remove_file(&self.socket);
    }
}

impl Drop for Editor {
    fn drop(&mut self) {
        self.disconnect();
    }
}

/// What to tell the user about such a file
pub fn message(file: &Path) -> String {
    format!(
        "your changes were not sent back to the VM. They are in {}",
        file.display()
    )
}

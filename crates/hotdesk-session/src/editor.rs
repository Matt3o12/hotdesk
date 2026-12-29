//! Connects the editor in the VM with the one of the user, for one terminal.

use std::{
    ffi::OsString,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::Duration,
};

use anyhow::{Context, Result};
use hotdesk_editor::{Editor, Setup, Shortcut, message};
use hotdesk_editor_request::SOCKET;
use hotdesk_input::Requests;
use hotdesk_notice::notice;
use hotdesk_running::new_id;
use hotdesk_ssh::Connection;

/// Followed by an ID. Each terminal has one in the VM.
const REMOTE: &str = "/tmp/.hotdesk-editor-";

/// The editor of the user
#[derive(Debug, Clone)]
pub struct Editing {
    /// For a shell, like that of Git
    pub command: String,
    /// For copies of files. No VM can see it.
    pub folder: PathBuf,
    /// That of the agent, if it runs in this terminal
    pub shortcut: Option<Shortcut>,
    pub delay: Duration,
}

/// One terminal whose programs can use the editor
pub struct Desk {
    editor: Editor,
    folder: PathBuf,
    /// The name of the socket in there
    socket: String,
    /// Where it appears in the VM
    remote: String,
}

impl Editing {
    /// `folder` is that of the session, and `socket` a new name for a file in there. Without the result, programs use the
    /// editor in the VM.
    pub fn listen(self, folder: &Path, socket: String) -> Option<(Desk, Requests)> {
        let listen = || -> Result<_> {
            let id = new_id().context("cannot choose an ID")?;
            let (editor, requests) = Editor::listen(Setup {
                command: self.command,
                folder: self.folder,
                socket: folder.join(&socket),
                shortcut: self.shortcut,
                delay: self.delay,
            })?;
            let desk = Desk {
                editor,
                folder: folder.to_owned(),
                socket,
                remote: format!("{REMOTE}{id}"),
            };
            Ok((desk, requests))
        };
        listen()
            .inspect_err(|error| {
                notice(format!(
                    "files open in the editor of the VM, not in yours: {error:#}"
                ));
            })
            .ok()
    }
}

impl Desk {
    /// How the programs in this terminal find it
    pub fn variable(&self) -> (String, OsString) {
        (SOCKET.to_owned(), self.remote.clone().into())
    }

    /// The connection is a separate one, because a dialog suspends that of the terminal. If it fails, programs use the
    /// editor in the VM.
    pub fn connect(&mut self, connection: &Connection) {
        let mut ssh: Command = connection.share(&self.remote, &self.folder, &self.socket);
        ssh.stdin(Stdio::piped());
        if let Ok(ssh) = ssh.spawn() {
            self.editor.connect(ssh);
        }
    }

    /// Once nobody uses the terminal any more. Waits for a moment if changes are on their way to the VM.
    pub fn finish(self) -> Lost {
        Lost(self.editor.finish())
    }
}

/// The files whose changes did not reach the VM
#[must_use]
pub struct Lost(Vec<PathBuf>);

impl Lost {
    /// Once the terminal can show messages.
    pub fn tell(&self) {
        for file in &self.0 {
            notice(message(file));
        }
    }
}

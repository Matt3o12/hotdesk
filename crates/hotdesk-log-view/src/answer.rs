//! Asks a running VM for its journal.

use std::{
    iter::from_fn,
    process::Stdio,
    sync::mpsc::{Receiver, RecvTimeoutError, TryRecvError, sync_channel},
    thread::{JoinHandle, sleep, spawn},
    time::{Duration, Instant},
};

use anyhow::{Context, Result};
use hotdesk_ssh::{Client, Connection};

use crate::{
    Line,
    journal::{Journal, Part, command},
};

/// How long to wait for a VM, which can hang. The rest is worth seeing without it.
pub const PATIENCE: Duration = Duration::from_secs(3);

/// How many lines can wait to be shown. After that, the VM has to wait.
const MAX_WAITING: usize = 1000;

/// What the journal of a VM says. Everything about it ends when this is dropped.
pub struct Answer {
    client: Client,
    lines: Receiver<Line>,
    /// Returns the cursor of the last entry.
    reader: JoinHandle<Option<String>>,
    is_late: bool,
    has_ended: bool,
}

/// `connection` leads to the VM, for any user.
pub fn ask(connection: &Connection, part: Part) -> Result<Answer> {
    let connection = Connection {
        // The user in the VM cannot read everything.
        user: "root".into(),
        ..connection.clone()
    };
    let mut ssh = connection.script(command(part).as_ref());
    ssh.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    let mut client = Client::start(&mut ssh)?;
    let output = client.0.stdout.take().context("ssh has no output")?;
    let (sender, lines) = sync_channel(MAX_WAITING);
    let mut journal = Journal::new(output);
    let reader = spawn(move || {
        for line in journal.by_ref() {
            if sender.send(line).is_err() {
                break;
            }
        }
        journal.cursor().map(ToOwned::to_owned)
    });
    Ok(Answer {
        client,
        lines,
        reader,
        is_late: false,
        has_ended: false,
    })
}

impl Answer {
    /// All lines. This is also the end if the VM takes too long for the next one.
    pub fn all(&mut self) -> impl Iterator<Item = Line> {
        from_fn(|| {
            let line = self.lines.recv_timeout(PATIENCE);
            self.is_late = line == Err(RecvTimeoutError::Timeout);
            line.ok()
        })
    }

    /// The lines that are already there
    pub fn arrived(&mut self) -> impl Iterator<Item = Line> {
        from_fn(|| {
            let line = self.lines.try_recv();
            self.has_ended = line == Err(TryRecvError::Disconnected);
            line.ok()
        })
    }

    /// Whether [`Answer::arrived`] has found that nothing more can come
    pub fn has_ended(&self) -> bool {
        self.has_ended
    }

    /// To be used after [`Answer::all`]. Returns whether that was really everything, and the cursor of the last entry.
    pub fn finish(self) -> Result<(bool, Option<String>)> {
        let Self {
            mut client,
            lines,
            reader,
            is_late,
            ..
        } = self;
        let is_complete = !is_late && succeeds(&mut client)?;
        // This ends the reader, whatever it waits for.
        drop((client, lines));
        Ok((is_complete, reader.join().unwrap_or_default()))
    }
}

/// Whether it ends by itself, and with success
fn succeeds(client: &mut Client) -> Result<bool> {
    let start = Instant::now();
    loop {
        match client.exit()? {
            Some(status) => return Ok(status.success()),
            None if start.elapsed() > PATIENCE => return Ok(false),
            None => sleep(Duration::from_millis(5)),
        }
    }
}

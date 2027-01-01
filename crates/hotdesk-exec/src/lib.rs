//! Runs another program in the VM of a session that already runs, and connects the terminal to it.
//!
//! The VM belongs to the session. Nothing here can end it, and when the session ends, so does the program.

use std::{
    ffi::OsString,
    fs::File,
    os::fd::OwnedFd,
    path::PathBuf,
    process::Stdio,
    sync::atomic::Ordering::Relaxed,
    time::{Duration, Instant},
};

use anyhow::{Context, Result, bail};
use hotdesk_input::Requests;
use hotdesk_running::new_id;
use hotdesk_session::{
    Desk, Editing, Editor, Entrance, LOST_TIMEOUT, Lost, Outcome, Signals, start_program,
};
use hotdesk_ssh::{Client, Connection, Program, SSH_ERROR, code, silent};
use hotdesk_suspend::Stops;
use hotdesk_terminal::Terminal;
use tracing::{info, warn};

/// How long the VM may take to pass on a signal.
const SIGNAL_TIMEOUT: Duration = Duration::from_secs(2);

/// Why a program is over
enum End {
    Exited(u8),
    /// A signal asked hotdesk to end.
    Stopped(i32),
    /// The session does not go on.
    Session,
    /// The session goes on, but the program cannot be reached any more.
    Lost,
}

/// Returns when the program has ended. `folder` is where it starts, and `name` that of the session. `copies` is a folder for
/// files that the user edits, which no VM can see.
pub fn run(
    entrance: Entrance,
    name: &str,
    command: Vec<OsString>,
    folder: PathBuf,
    copies: PathBuf,
) -> Result<Outcome> {
    let signals = Signals::register()?;
    let terminal = Terminal::save();
    let id = new_id().context("cannot choose an ID for the program")?;
    let editor = entrance.editor.filter(|_| terminal.is_interactive());
    let editor = editor.and_then(|Editor { command, delay }| {
        let editing = Editing {
            command,
            folder: copies,
            // Nobody knows which keys open an editor in the program.
            shortcut: None,
            delay,
        };
        // Not longer than the names of the session's own sockets
        editing.listen(&entrance.folder, id.chars().take(7).collect())
    });
    let (mut desk, requests) = editor.unzip();
    let mut program = Program {
        id,
        command,
        folder: Some(folder),
        environment: entrance.variables,
        terminal: terminal.is_interactive(),
        stops: None,
    };
    let stops = if program.terminal {
        let name: String = program.id.chars().take(7).chain(['z']).collect();
        let socket = entrance.folder.join(name);
        Some(Stops::listen(socket, signals.share())?)
    } else {
        None
    };
    program.stops = stops.as_ref().map(|stops| stops.socket().to_owned());
    let was_over = stops.as_ref().map(Stops::was_over);
    program
        .environment
        .extend(desk.as_ref().map(Desk::variable));
    let connection = entrance.connection;
    info!("running another program in the session");
    let end = connect(
        &connection,
        &program,
        &entrance.end,
        &signals,
        desk.as_mut(),
        requests,
        stops,
    );
    let lost = desk.map(Desk::finish);
    match &end {
        Ok(End::Exited(status)) => info!("the other program has ended with status {status}"),
        Ok(End::Stopped(signal)) => info!("the other program is given up after signal {signal}"),
        Ok(End::Session) => info!("the other program has ended together with the session"),
        Ok(End::Lost) => warn!("the connection to the other program was lost"),
        Err(error) => warn!("the other program is given up: {error:#}"),
    }
    if matches!(end, Ok(End::Exited(_))) {
        terminal.restore();
    } else if !was_over.is_some_and(|over| over.load(Relaxed)) {
        terminal.reset();
    }
    lost.iter().for_each(Lost::tell);
    match end? {
        End::Exited(status) => Ok(Outcome::Exited(status)),
        End::Stopped(signal) => {
            // Without a terminal, the program would not notice that nobody waits for it any more.
            if !program.terminal {
                pass_on(signal, &connection, &program, &signals)?;
            }
            Ok(Outcome::Stopped(signal))
        }
        End::Session => bail!("the session '{name}' has ended, and everything in its VM with it"),
        End::Lost => bail!("the connection to the session '{name}' was lost"),
    }
}

/// Runs the program until it ends. `over` can be read once the session ends.
fn connect(
    connection: &Connection,
    program: &Program,
    over: &OwnedFd,
    signals: &Signals,
    desk: Option<&mut Desk>,
    requests: Option<Requests>,
    stops: Option<Stops>,
) -> Result<End> {
    let mut ssh = connection.command(program, None)?;
    if program.terminal {
        // Only messages of ssh itself go there, and hotdesk has better ones.
        ssh.stderr(Stdio::null());
    }
    let (mut client, input) = start_program(ssh, None, requests, stops)?;
    if let Some(desk) = desk {
        desk.connect(connection);
    }
    let end = wait(Some(&mut client), over, signals, None);
    // A dialog stops the connection. If an editor is still open, this waits until the user closes it.
    drop(input);
    let end = end?;
    if !matches!(end, End::Exited(SSH_ERROR)) {
        return Ok(end);
    }
    // This is also how ssh reports its own errors. The session needs some time to find out that its VM is gone.
    let deadline = Some(Instant::now() + 2 * LOST_TIMEOUT);
    let mut check = Client::start(silent(&mut connection.check_ended(program)))?;
    match wait(Some(&mut check), over, signals, deadline)? {
        End::Exited(0) => Ok(End::Exited(SSH_ERROR)),
        End::Exited(_) => wait(None, over, signals, deadline),
        end => Ok(end),
    }
}

/// Waits for the client, if there is one. After the deadline, the connection counts as lost.
fn wait(
    mut client: Option<&mut Client>,
    over: &OwnedFd,
    signals: &Signals,
    deadline: Option<Instant>,
) -> Result<End> {
    let mut is_over = false;
    loop {
        // The terminal sends Ctrl-C to the client as well, whose end is only a consequence.
        if let Some(signal) = signals.stop() {
            return Ok(End::Stopped(signal));
        }
        let exit = client.as_mut().map(|client| client.exit()).transpose()?;
        if let Some(status) = exit.flatten() {
            return Ok(End::Exited(code(status).unwrap_or(SSH_ERROR)));
        }
        if is_over {
            return Ok(End::Session);
        }
        if deadline.is_some_and(|deadline| Instant::now() >= deadline) {
            return Ok(End::Lost);
        }
        is_over = signals.wait(Some(over), deadline)?;
    }
}

fn pass_on(
    signal: i32,
    connection: &Connection,
    program: &Program,
    signals: &Signals,
) -> Result<()> {
    let mut client = Client::start(silent(&mut connection.signal(program, signal)))?;
    let deadline = Instant::now() + SIGNAL_TIMEOUT;
    while client.exit()?.is_none() && Instant::now() < deadline {
        signals.wait(None::<&File>, Some(deadline))?;
    }
    Ok(())
}

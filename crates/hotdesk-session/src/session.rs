//! The VM of a session, from its start until everything is stored.

use std::{
    ffi::{OsStr, OsString},
    path::{Path, PathBuf},
    sync::atomic::Ordering::Relaxed,
    time::{Duration, Instant},
};

use anyhow::Result;
use hotdesk_control::{Answer, Editor};
use hotdesk_notice::notice;
use hotdesk_rules::{Kept, Plan};
use hotdesk_running::Newcomer;
use hotdesk_ssh::Program;
use hotdesk_suspend::Stops;
use hotdesk_terminal::Terminal;
use tracing::{info, warn};

use crate::{
    DiskGone, Outcome, Programs, Setup, Signals,
    editor::{Desk, Editing, Lost},
    ending::Step,
    files::{CLIENTS_PER_PROGRAM, Files},
    input::{paste, start_program},
    outcome,
    start::{
        EDITOR_SOCKET, LATER_SOCKET, Prestart, SSH_PORT, SSH_SOCKET, STOPS_SOCKET, extra_disks,
    },
    storing::{Left, Storing, store, title},
    vm::{End, Vm},
};

/// What only the VM of a session gets, in which the user works.
pub struct UserSession<'a> {
    /// How the session introduces itself to others
    pub newcomer: Newcomer,
    /// What to run in the VM.
    pub command: Vec<OsString>,
    /// Where to run it, a path in the VM.
    pub current: PathBuf,
    /// What the VM receives from the host.
    pub plan: &'a Plan,
    /// Those of [`Plan::variables`] that other programs get, which the user starts later in the same VM.
    pub shared_variables: Vec<(String, OsString)>,
    pub programs: Vec<Programs>,
    /// Whether the VM can run VMs of its own.
    pub nested: bool,
    /// How the VM recognises the platform's translator for programs of `x86_64`, if it gets that.
    pub translator: Option<&'static str>,
    /// The ports of the VM that are available on the host from the start, each of them once.
    pub ports: Vec<u16>,
    /// Without it, only text can be pasted.
    pub paste: Option<Paste>,
    /// Opens files of the VM on the host. Without it, nothing of that runs.
    pub editor: Option<Editing>,
    /// The disks for what the plan keeps
    pub caches: Caches<'a>,
    /// Something to find out at the end.
    pub question: Option<Question<'a>>,
}

/// Lets the user paste images and files.
#[derive(Debug, Clone)]
pub struct Paste {
    /// The program that reads the clipboard
    pub clipboard: PathBuf,
    /// The files in these folders need no question. Free of links
    pub allowed: Vec<PathBuf>,
    /// How long a dialog is there before keys count
    pub delay: Duration,
}

/// Where the disks come from and go to that later sessions get again. There is one for each [`Kept`] of the plan.
#[derive(Clone)]
pub struct Caches<'a> {
    /// Creates this disk at this path.
    pub open: &'a dyn Fn(Kept, &Path) -> Result<()>,
    /// Receives this disk at the end and moves it, if the session has changed something on it. The VM is
    /// gone by then, and the disk is complete and stored for certain. It is deleted if it is not moved.
    pub keep: &'a dyn Fn(Kept, &Path) -> Result<()>,
}

/// A script that runs in the VM after the program has ended. The agent has controlled the VM until then,
/// so it can choose the answer.
#[derive(Clone)]
pub struct Question<'a> {
    pub script: &'a OsStr,
    /// Receives what the script prints if it succeeds, up to a small limit. The VM is gone by then, and
    /// the terminal can be used for messages.
    pub answer: &'a dyn Fn(&[u8]),
}

/// What is known about a session, also if it has failed.
#[derive(Debug, Default)]
struct State {
    /// The program has started, or was about to.
    connected: bool,
    /// What the VM says to the question at the end
    answer: Option<Vec<u8>>,
    /// The terminal belongs to hotdesk again.
    has_left: bool,
}

impl State {
    /// Puts the terminal in order once the program does not use it any more.
    fn leave(&mut self, terminal: &Terminal, end: &Result<u8, End>, signals: &Signals) {
        if self.has_left {
            return;
        }
        self.has_left = true;
        let ended_by_itself = end.is_ok() && signals.stop().is_none();
        if self.connected && !ended_by_itself {
            terminal.reset();
        } else {
            terminal.restore();
        }
    }
}

/// Runs a program for the user. Fails with [`DiskGone`] if that is the reason. Returns when the VM is gone.
pub fn run(setup: &Setup, session: &UserSession, signals: &Signals) -> Result<Outcome> {
    let terminal = Terminal::save();
    let mut state = State::default();
    let result = run_in_vm(setup, session, signals, &terminal, &mut state);
    let is_disk_gone = matches!(&result, Err(End::Failed(error)) if error.is::<DiskGone>());
    state.leave(&terminal, &result, signals);
    // Then there is another start.
    let is_repeated = is_disk_gone && signals.stop().is_none();
    if !is_repeated {
        log_end(&result, signals);
        signals.begin_step(Step::CLEANING_UP);
    }
    if let (Some(question), Some(answer)) = (&session.question, state.answer) {
        (question.answer)(&answer);
    }
    outcome(result, signals)
}

/// Errors that the VM has caused are already in the log.
fn log_end(result: &Result<u8, End>, signals: &Signals) {
    match (result, signals.stop()) {
        (_, Some(signal)) => info!("the session has ended after signal {signal}"),
        (Ok(status), None) => info!("the session has ended with status {status}"),
        (Err(End::VmLost(_) | End::Stopped), None) => warn!("the session has ended early"),
        (Err(End::Failed(error)), None) => warn!("the session has failed: {error:#}"),
    }
}

fn run_in_vm(
    setup: &Setup,
    session: &UserSession,
    signals: &Signals,
    terminal: &Terminal,
    state: &mut State,
) -> Result<u8, End> {
    let kept = session.plan.kept();
    let extra = extra_disks(&kept, &session.caches, &session.programs);
    let prestart = Prestart::new(setup, session.plan, extra, Some(session), signals)?;
    let cache_disks: Vec<_> = prestart.disks().take(kept.len()).collect();
    let mut program = Program {
        id: String::new(),
        command: session.command.clone(),
        folder: Some(session.current.clone()),
        environment: session.plan.variables.clone(),
        terminal: terminal.is_interactive(),
        stops: None,
    };
    let stops = if program.terminal {
        let socket = prestart.run.path().join(STOPS_SOCKET);
        Some(Stops::listen(socket, signals.share())?)
    } else {
        None
    };
    program.stops = stops.as_ref().map(|stops| stops.socket().to_owned());
    let was_over = stops.as_ref().map(Stops::was_over);
    let editor = session.editor.clone().filter(|_| program.terminal);
    let editor =
        editor.and_then(|editor| editor.listen(prestart.run.path(), EDITOR_SOCKET.to_owned()));
    let (mut desk, requests) = editor.unzip();
    program
        .environment
        .extend(desk.as_ref().map(Desk::variable));
    let ssh = prestart.relay_main_program(&program)?;

    let mut vm = prestart.start(signals)?;
    let_others_in(setup, session, &vm)?;
    let pasting = session.paste.as_ref().filter(|_| program.terminal);
    let pasting = pasting.map(|pasting| {
        let copies = vm.run.path().join("pasted");
        paste(pasting, session.plan, copies, &vm.connection)
    });
    let (mut client, mut input) = start_program(ssh, pasting, requests, stops)?;
    if let Some(desk) = &mut desk {
        desk.connect(&vm.connection);
    }
    let end = vm.wait_for_program(&mut client, &program);

    info!("the program is over");
    let start = Instant::now();
    // Other programs in the VM end before it stores everything.
    vm.door.close();
    state.connected = vm.is_logged_in();
    let mut storing =
        Storing::new("saving everything takes a moment. Ctrl-C shows what is lost by quitting");
    signals.set_vm(vm.run.vm_process()?);
    let title = (!kept.is_empty()).then(|| title(&kept));
    signals.begin_step(if state.connected {
        Step::storing(title.as_deref(), &session.plan.finishes)
    } else {
        Step::CLEANING_UP
    });

    // A dialog stops the connection, which could then not end by itself and would have to be killed.
    if let Some(input) = &mut input {
        input.stop();
    }
    let lost = desk.map(Desk::finish);
    // The program can write until its connection ends.
    drop(client);
    // From now on, the terminal belongs to hotdesk again.
    drop(input);
    if !state.connected {
        return end;
    }

    state.has_left = was_over.is_some_and(|over| over.load(Relaxed));
    // From now on, there can be messages, and Ctrl-C belongs to hotdesk.
    state.leave(terminal, &end, signals);
    lost.iter().for_each(Lost::tell);
    let left = Left {
        plan: session.plan,
        question: session.question.as_ref(),
        caches: &session.caches,
        disks: &cache_disks,
        is_lost: matches!(end, Err(End::VmLost(_) | End::Failed(_))),
        tell: &|loss, message| {
            warn!("{loss}");
            notice(message);
        },
    };
    state.answer = store(&left, &mut vm, &mut storing);
    info!("storing everything took {:.1?}", start.elapsed());
    end
}

/// From now on, the user can run other programs in the VM.
fn let_others_in(setup: &Setup, session: &UserSession, vm: &Vm) -> Result<()> {
    let folder = vm.run.path();
    let max = Files::new().programs;
    let clients = hotdesk_relay::listen(
        &folder.join(LATER_SOCKET),
        folder.join(SSH_SOCKET),
        setup.backend.greeting(SSH_PORT),
        CLIENTS_PER_PROGRAM * max,
    )?;
    let editor = session.editor.as_ref().map(|editor| Editor {
        command: editor.command.clone(),
        delay: editor.delay,
    });
    let answer = Answer::Entered {
        project: session.newcomer.project.clone().into(),
        variables: session.shared_variables.clone(),
        editor,
    };
    vm.door.open(answer, clients, max)
}

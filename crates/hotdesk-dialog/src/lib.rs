//! Asks the user something on their terminal while another program uses it, whose output hotdesk does not see.
//!
//! The program is stopped meanwhile. On the main screen, the dialog is on the alternate one, and leaving that brings
//! everything back. If the program already uses the alternate one, it has to draw everything again, which it does when
//! the window seems to have another size for a moment.
//!
//! In the same way, a program of the host can use the terminal for as long as it needs.

mod answer;
mod input;
mod pause;
mod press;
mod proof;
mod screen;
mod terminal;
mod text;

use std::{
    io::{PipeReader, stdin},
    os::fd::OwnedFd,
    thread::sleep,
    time::{Duration, Instant},
};

use anyhow::Result;
use rustix::{
    io::write,
    process::{Pid, Signal, kill_process},
    termios::{Winsize, tcgetwinsize, tcsetwinsize},
};

pub use crate::pause::Paused;
pub use crate::press::Press;
pub use crate::terminal::{cannot_work, check, output};
use crate::{
    answer::{Judge, Step},
    input::Input,
    screen::{State, draw, ground, show},
    terminal::{Asked, Terminal, Wait},
    text::Layout,
};

/// How long the terminal may take for something if there is no dialog
const PATIENCE: Duration = Duration::from_secs(60);

/// How long the end of the dialog may wait for the rest of something, such as pasted text
const END_LIMIT: Duration = Duration::from_secs(5);

/// How long the window seems to have another size. Shorter, and programs do not notice it.
const REDRAW: Duration = Duration::from_millis(150);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Dialog {
    /// What happens if the user agrees
    pub title: String,
    /// Exactly what this is about
    pub subjects: Vec<Subject>,
    /// What the user should know about it
    pub text: String,
    pub choices: Vec<Choice>,
    /// What any other key does
    pub otherwise: &'static str,
    /// No key counts before this, or while the user still types.
    pub delay: Duration,
    /// The dialog goes away after this. The program has to wait in the meantime.
    pub limit: Duration,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Subject {
    /// Can come from anybody. It is shown completely, and what would hide or move something is made visible.
    pub name: String,
    /// Can be empty.
    pub details: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Choice {
    /// An ASCII character that needs no Ctrl or the like
    pub key: char,
    /// One or two words
    pub meaning: &'static str,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reply {
    /// The key of the choice
    Chosen(char),
    /// Another key
    Declined,
    /// Nobody has pressed a key for a long time.
    Expired,
    /// This terminal does not say what is necessary to bring the screen back, or does not show the dialog, so nobody could
    /// agree.
    Impossible,
    /// The session ends.
    Stopped,
}

/// The program that uses the terminal, and how it gets its input
pub struct Program<'a> {
    /// A child process. It has to write to an [`output`] of its own.
    pub id: Pid,
    /// The terminal that it reads from, and whose size it uses
    pub theirs: &'a OwnedFd,
    /// The other side of it. What is written here is input for the program.
    pub ours: &'a OwnedFd,
    /// Readable when the window has another size
    pub resized: &'a PipeReader,
    /// Readable or closed when the session ends
    pub stopped: &'a PipeReader,
}

/// The user's terminal has to be standard input and output, and give every byte at once.
///
/// `rest` has everything that has come from the terminal since the last complete key, and that the program has not got
/// yet. Afterwards, it is what the program has to get: this, keys from before the dialog, and what the terminal says by
/// itself.
pub fn ask(program: &Program, dialog: &Dialog, rest: &mut Vec<u8>) -> Reply {
    // Whatever fails here, nobody has agreed to anything.
    use_terminal(program, Some(dialog), None, rest).unwrap_or(Reply::Impossible)
}

/// Whether the window is large enough for everything in it
pub fn fits(dialog: &Dialog) -> bool {
    let layout = |size: Winsize| layout(dialog, size, terminal::is_unicode());
    tcgetwinsize(stdin()).is_ok_and(|size| layout(size).fits)
}

fn layout(dialog: &Dialog, size: Winsize, is_unicode: bool) -> Layout {
    let (rows, columns) = (size.ws_row.max(1).into(), size.ws_col.max(1).into());
    Layout::new(dialog, rows, columns, is_unicode)
}

/// Something that uses the terminal
pub struct Work<'a> {
    /// The key of the choice with which the user agrees to it
    pub agreed: char,
    /// It gets an empty screen, on which it can do whatever it wants, and all of the input. The settings of the terminal
    /// have to be the same again when it returns.
    pub run: &'a mut dyn FnMut(),
}

/// The same as [`ask`], but does the work if the user agrees. Without a dialog, this is like an immediate agreement. If it
/// is not possible to bring the screen back, the work is not done.
pub fn lend(program: &Program, dialog: Option<&Dialog>, work: Work, rest: &mut Vec<u8>) -> Reply {
    use_terminal(program, dialog, Some(work), rest).unwrap_or(Reply::Impossible)
}

fn use_terminal(
    program: &Program,
    dialog: Option<&Dialog>,
    work: Option<Work>,
    rest: &mut Vec<u8>,
) -> Result<Reply> {
    if cannot_work() {
        return Ok(Reply::Impossible);
    }
    let terminal = Terminal {
        output: output()?,
        resized: Some(program.resized),
        stopped: Some(program.stopped),
        patience: dialog.map_or(PATIENCE, |dialog| dialog.limit),
    };
    let paused = Paused::new(program.id)?;
    let mut to_redraw = None;
    let reply = use_screen(&terminal, dialog, work, rest, &mut to_redraw);
    drop(paused);
    // The answer counts, whatever happens to the screen now.
    let _ = match to_redraw {
        Some(state) if !matches!(reply, Ok(Reply::Stopped)) => program.redraw(&terminal, &state),
        // Also without a dialog, because the size could have changed since then.
        _ => terminal.size().and_then(|size| program.resize(size)),
    };
    reply
}

/// If the program has to draw everything again, `to_redraw` is the state of the terminal.
fn use_screen(
    terminal: &Terminal,
    dialog: Option<&Dialog>,
    work: Option<Work>,
    rest: &mut Vec<u8>,
    to_redraw: &mut Option<State>,
) -> Result<Reply> {
    terminal.print(&ground())?;
    let state = match terminal.state(rest)? {
        Asked::Known(state) => state,
        Asked::Unknown => return Ok(Reply::Impossible),
        Asked::Cancelled => {
            *to_redraw = Some(State::default());
            return Ok(Reply::Declined);
        }
        Asked::Stop => return Ok(Reply::Stopped),
    };
    if state.is_alternate {
        *to_redraw = Some(state.clone());
    }
    let shown = Shown::new(terminal, &state)?;
    let reply = match (dialog, &work) {
        (Some(dialog), _) => {
            let mut judge = Judge::new(Input::after(rest), dialog.delay, Instant::now());
            let reply = answer(terminal, dialog, &mut judge, rest);
            finish(terminal, &mut judge, rest);
            reply?
        }
        (None, Some(work)) => Reply::Chosen(work.agreed),
        (None, None) => Reply::Declined,
    };
    if let Some(work) = work
        && reply == Reply::Chosen(work.agreed)
    {
        terminal.print(&state.lend())?;
        (work.run)();
        // It can have ended in the middle of something, and on the other screen.
        terminal.print(&ground())?;
        let now = terminal.state(rest);
        let is_same = matches!(now, Ok(Asked::Known(state)) if state.is_alternate);
        terminal.print(&state.take_back(is_same))?;
    }
    drop(shown);
    Ok(reply)
}

fn answer<'a>(
    terminal: &Terminal,
    dialog: &'a Dialog,
    judge: &mut Judge<'a>,
    rest: &mut Vec<u8>,
) -> Result<Reply> {
    let is_unicode = terminal::is_unicode();
    let end = Instant::now() + dialog.limit;
    // Again from the start whenever the window has another size, because the user has not seen that yet.
    loop {
        let size = terminal.size()?;
        let (rows, columns) = (size.ws_row.max(1).into(), size.ws_col.max(1).into());
        let layout = layout(dialog, size, is_unicode);
        terminal.print(&draw(&layout, rows, columns, is_unicode, false))?;
        let choices: &[_] = if layout.fits { &dialog.choices } else { &[] };
        judge.restart(choices, dialog.delay, Instant::now());
        loop {
            let deadline = judge.deadline().map_or(end, |next| next.min(end));
            let bytes = match terminal.wait(deadline)? {
                Wait::Stop => return Ok(Reply::Stopped),
                Wait::Resized => break,
                Wait::Late if Instant::now() >= end => return Ok(Reply::Expired),
                Wait::Late => None,
                Wait::Bytes(bytes) => Some(bytes),
            };
            match judge.feed(bytes.as_deref(), Instant::now(), rest) {
                Some(Step::Reply(reply)) => return Ok(reply),
                Some(Step::ShowKeys) => {
                    let view = show(&layout, rows, columns, is_unicode);
                    terminal.print(&judge.ask(view, Instant::now()))?;
                }
                // The signal about the new size may still be on its way.
                Some(Step::Misplaced) if terminal.size()? != size => break,
                Some(Step::Misplaced) => return Ok(Reply::Impossible),
                None => {}
            }
        }
    }
}

/// Waits for the end of what has begun to arrive.
fn finish(terminal: &Terminal, judge: &mut Judge, rest: &mut Vec<u8>) {
    let end = Instant::now() + END_LIMIT;
    while let Some(time) = judge.unfinished() {
        let now = Instant::now();
        // Something could always come.
        let bytes = if now >= end {
            None
        } else {
            match terminal.wait(end.min(now + time)) {
                Ok(Wait::Bytes(bytes)) => Some(bytes),
                Ok(Wait::Resized) => continue,
                Ok(Wait::Late) => None,
                Ok(Wait::Stop) | Err(_) => break,
            }
        };
        judge.finish(bytes.as_deref(), Instant::now(), rest);
    }
    rest.extend(judge.release());
}

impl Program<'_> {
    /// Makes a full-screen program draw everything again.
    fn redraw(&self, terminal: &Terminal, state: &State) -> Result<()> {
        let size = terminal.size()?;
        let mut other = size;
        // One row less, so nothing is drawn where there is nothing
        other.ws_row = if size.ws_row > 1 { size.ws_row - 1 } else { 2 };
        self.resize_for(state, other)?;
        sleep(REDRAW);
        self.resize_for(state, terminal.size()?)
    }

    /// The terminal reports only real changes, so the program gets a report about this one from here.
    fn resize_for(&self, state: &State, size: Winsize) -> Result<()> {
        self.resize(size)?;
        if state.reports_size() {
            let Winsize {
                ws_row,
                ws_col,
                ws_xpixel,
                ws_ypixel,
            } = size;
            let report = format!("\x1b[48;{ws_row};{ws_col};{ws_ypixel};{ws_xpixel}t");
            write(self.ours, report.as_bytes())?;
        }
        Ok(())
    }

    fn resize(&self, size: Winsize) -> Result<()> {
        tcsetwinsize(self.theirs, size)?;
        let _ = kill_process(self.id, Signal::WINCH);
        Ok(())
    }
}

/// The dialog is on the screen until this is dropped, also after an error or a panic.
struct Shown<'a> {
    terminal: &'a Terminal<'a>,
    state: &'a State,
}

impl<'a> Shown<'a> {
    fn new(terminal: &'a Terminal, state: &'a State) -> Result<Self> {
        let shown = Self { terminal, state };
        terminal.print(&state.enter(terminal::may_have_images()))?;
        Ok(shown)
    }
}

impl Drop for Shown<'_> {
    fn drop(&mut self) {
        let _ = self.terminal.print(&self.state.leave());
    }
}

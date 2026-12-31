//! The user's terminal, and what it says about itself.

use std::{
    env::{var, var_os},
    io::{IsTerminal, PipeReader, stdin, stdout},
    os::fd::{AsFd, OwnedFd},
    time::{Duration, Instant},
};

use anyhow::{Result, bail};
use rustix::{
    event::{PollFd, PollFlags, Timespec, poll},
    fs::{Mode, OFlags, open},
    io::{Errno, read, write},
    process::getpgrp,
    termios::{
        LocalModes, OptionalActions, SpecialCodeIndex, Winsize, tcgetattr, tcgetpgrp, tcgetwinsize,
        tcsetattr, ttyname,
    },
};

use crate::{
    input::{Answer, Input, Token},
    proof::{Proof, random},
    screen::{State, probe, probed, queries, report},
};

/// The terminal can be behind another connection.
const ANSWER_TIMEOUT: Duration = Duration::from_secs(1);

/// How long the marks can come after what may be the last answer
const LAST_TIMEOUT: Duration = Duration::from_millis(150);

/// How long the terminal may take to accept something at the end of the session
const LAST_PRINT_TIMEOUT: Duration = Duration::from_secs(2);

/// Standard output, opened again so that writing to it never blocks. This only affects whoever uses this one.
pub fn output() -> Result<OwnedFd> {
    let flags = OFlags::WRONLY | OFlags::NOCTTY | OFlags::CLOEXEC | OFlags::NONBLOCK;
    let name = ttyname(stdout(), Vec::new())?;
    Ok(open(name, flags, Mode::empty())?)
}

/// Terminals that would show the questions as text, or that cannot show a dialog at all. This does not ask them.
pub fn cannot_work() -> bool {
    let is = |name, value: &str| var_os(name).is_some_and(|found| found == value);
    var_os("TERM").is_none()
        || is("TERM", "dumb")
        || is("TERM", "")
        || is("TERM_PROGRAM", "Apple_Terminal")
}

/// Whether the terminal may understand the sequences of kitty for images. All others ignore them, except these two.
pub fn may_have_images() -> bool {
    // tmux would take the sequence for the title of the window, and the console of Linux could show it as text.
    let is_other = |term: &str| {
        ["tmux", "screen", "linux"]
            .iter()
            .any(|name| term.starts_with(name))
    };
    var_os("TMUX").is_none() && !var("TERM").is_ok_and(|term| is_other(&term))
}

/// Whether the terminal can show other characters than ASCII, as programs usually find it out
pub fn is_unicode() -> bool {
    let names = ["LC_ALL", "LC_CTYPE", "LANG"];
    let mut values = names.iter().filter_map(|name| var(name).ok());
    is_utf8(&values.find(|value| !value.is_empty()).unwrap_or_default())
}

fn is_utf8(locale: &str) -> bool {
    let locale = locale.to_ascii_lowercase();
    locale.contains("utf-8") || locale.contains("utf8")
}

/// Whether the terminal of this process can show dialogs. Nothing if there is none, or if somebody else uses it. This
/// asks the terminal, but leaves nothing on the screen or in the input.
pub fn check() -> Option<bool> {
    let is_ours = || tcgetpgrp(stdin()).is_ok_and(|group| group == getpgrp());
    if !stdin().is_terminal() || !stdout().is_terminal() || !is_ours() {
        return None;
    }
    Some(!cannot_work() && Quiet::new().is_ok_and(|mut quiet| quiet.knows_enough()))
}

/// The terminal gives every byte at once and does not show it, until this is dropped.
struct Quiet {
    before: rustix::termios::Termios,
    /// Answers could still come, and must not look like something that the user has typed.
    is_unclear: bool,
}

impl Quiet {
    fn new() -> Result<Self> {
        let before = tcgetattr(stdin())?;
        let mut settings = before.clone();
        settings.local_modes &= !(LocalModes::ICANON | LocalModes::ECHO | LocalModes::ISIG);
        settings.special_codes[SpecialCodeIndex::VMIN] = 1;
        settings.special_codes[SpecialCodeIndex::VTIME] = 0;
        tcsetattr(stdin(), OptionalActions::Now, &settings)?;
        Ok(Self {
            before,
            is_unclear: true,
        })
    }

    fn knows_enough(&mut self) -> bool {
        let Ok(output) = output() else { return false };
        let terminal = Terminal {
            output,
            resized: None,
            stopped: None,
            patience: ANSWER_TIMEOUT,
        };
        let is_known = matches!(terminal.state(&mut Vec::new()), Ok(Asked::Known(_)));
        self.is_unclear = !is_known;
        is_known
    }
}

impl Drop for Quiet {
    fn drop(&mut self) {
        let when = if self.is_unclear {
            OptionalActions::Flush
        } else {
            OptionalActions::Now
        };
        let _ = tcsetattr(stdin(), when, &self.before);
    }
}

pub enum Asked<T> {
    Known(T),
    /// The terminal does not say it.
    Unknown,
    /// The user does not want to wait for the answer.
    Cancelled,
    /// The session ends.
    Stop,
}

pub enum Wait {
    Bytes(Vec<u8>),
    Resized,
    Late,
    Stop,
}

/// What is between the start and the end of each sequence, and its end
type Answers = Vec<(Vec<u8>, u8)>;

pub struct Terminal<'a> {
    pub output: OwnedFd,
    pub resized: Option<&'a PipeReader>,
    pub stopped: Option<&'a PipeReader>,
    /// How long it may take to accept something, as long as the session goes on, and to say which screen it shows
    pub patience: Duration,
}

impl Terminal<'_> {
    pub fn size(&self) -> Result<Winsize> {
        Ok(tcgetwinsize(&self.output)?)
    }

    /// Everything that is no answer goes to `rest`.
    ///
    /// Only the answer to the probe says which screen has to be there again, so this waits for it as long as the user
    /// does. Without it, the main screen stays, where nothing can get lost: a shell goes on below what is there, and a
    /// full-screen program can draw everything again.
    pub fn state(&self, rest: &mut Vec<u8>) -> Result<Asked<State>> {
        let mut input = Input::for_answers();
        let state = self.ask_for_state(&mut input, rest);
        rest.extend(input.release());
        state
    }

    fn ask_for_state(&self, input: &mut Input, rest: &mut Vec<u8>) -> Result<Asked<State>> {
        let answers = match self.exchange(&queries(), ANSWER_TIMEOUT, input, rest, None)? {
            Asked::Known(answers) => answers,
            Asked::Unknown | Asked::Cancelled => return Ok(Asked::Unknown),
            Asked::Stop => return Ok(Asked::Stop),
        };
        let mut state = State::default();
        for (content, end) in &answers {
            state.modes.extend(report(content, *end));
        }
        if let Some(is_alternate) = state.reported() {
            state.is_alternate = is_alternate;
            return Ok(Asked::Known(state));
        }
        let size = self.size()?;
        let Some(probe) = probe(size.ws_row, size.ws_col, random()) else {
            return Ok(Asked::Unknown);
        };
        let mut is_cancelled = false;
        let cancel = Some(&mut is_cancelled);
        let answers = match self.exchange(&probe, self.patience, input, rest, cancel)? {
            Asked::Known(answers) => answers,
            Asked::Unknown | Asked::Cancelled => Vec::new(),
            Asked::Stop => return Ok(Asked::Stop),
        };
        let positions = answers.into_iter().filter(|(_, end)| *end == b'R');
        let positions: Vec<_> = positions
            .map(|(position, _)| String::from_utf8_lossy(&position).into_owned())
            .collect();
        let known = probed(&positions);
        let back = match (&known, positions.first()) {
            (Some((_, back)), _) => back.clone(),
            (None, Some(start)) => format!("\x1b[{start}H"),
            // A new line at the end of the window
            (None, None) => format!("\x1b[{};1H\n", size.ws_row),
        };
        self.print(&back)?;
        if is_cancelled {
            return Ok(Asked::Cancelled);
        }
        Ok(known.map_or(Asked::Unknown, |(is_alternate, _)| {
            state.is_alternate = is_alternate;
            Asked::Known(state)
        }))
    }

    /// Returns each CSI sequence that the terminal answers. Everything else goes to `rest`.
    ///
    /// With `is_cancelled`, Ctrl+C and Escape set it instead. The answer may then still come for a moment, so that the
    /// program does not get it.
    fn exchange(
        &self,
        text: &str,
        timeout: Duration,
        input: &mut Input,
        rest: &mut Vec<u8>,
        mut is_cancelled: Option<&mut bool>,
    ) -> Result<Asked<Answers>> {
        // What is between these answers can only be meant for hotdesk. Every terminal answers the last question, so
        // nobody has to wait for one that does not know the others.
        let (start, end) = (Proof::new(), Proof::new());
        let mut seen = Proof::default();
        self.print(&format!(
            "{}{text}{}\x1b[c",
            start.question(""),
            end.question("")
        ))?;
        let mut deadline = Instant::now() + timeout;
        let mut answers = Vec::new();
        let mut is_ours = false;
        let mut is_complete = false;
        // Without the marks, this is the last answer. It can also be one for the program that comes before the marks.
        let mut last = Vec::new();
        loop {
            let is_late = match self.wait(deadline)? {
                Wait::Stop => return Ok(Asked::Stop),
                Wait::Resized => continue,
                Wait::Late => true,
                Wait::Bytes(bytes) => {
                    input.feed(&bytes);
                    false
                }
            };
            while let Some((token, bytes)) = input.next(is_late) {
                if let Some(is_cancelled) = is_cancelled.as_deref_mut()
                    && token.answer() == Answer::Leave
                {
                    if !*is_cancelled {
                        deadline = deadline.min(Instant::now() + ANSWER_TIMEOUT);
                    }
                    *is_cancelled = true;
                    continue;
                }
                let Token::Csi {
                    content,
                    end: last_byte,
                } = token
                else {
                    rest.extend(bytes);
                    continue;
                };
                if let Some((mode, _)) = report(&content, last_byte) {
                    seen.push(mode);
                    if seen == start {
                        is_ours = true;
                    } else if seen == end {
                        is_ours = false;
                        is_complete = true;
                    }
                    if start.contains(mode) || end.contains(mode) {
                        continue;
                    }
                }
                if last_byte == b'c' && content.starts_with(b"?") && !is_ours {
                    rest.append(&mut last);
                    if is_complete {
                        // What has come together with the answers
                        while let Some((_, bytes)) = input.next(false) {
                            rest.extend(bytes);
                        }
                        return Ok(Asked::Known(answers));
                    }
                    last = bytes;
                    deadline = Instant::now() + LAST_TIMEOUT;
                } else if is_ours && matches!(last_byte, b'y' | b'R') {
                    answers.push((content, last_byte));
                } else {
                    rest.extend(bytes);
                }
            }
            if is_late {
                return Ok(Asked::Unknown);
            }
        }
    }

    pub fn wait(&self, deadline: Instant) -> Result<Wait> {
        loop {
            let stdin = stdin();
            let never = PollFlags::empty();
            let pipe = |pipe: Option<_>| match pipe {
                Some(pipe) => PollFd::new(pipe, PollFlags::IN),
                None => PollFd::from_borrowed_fd(self.output.as_fd(), never),
            };
            let mut fds = [
                pipe(self.stopped),
                pipe(self.resized),
                PollFd::from_borrowed_fd(stdin.as_fd(), PollFlags::IN),
            ];
            let left = Timespec::try_from(deadline.saturating_duration_since(Instant::now()))?;
            let count = match poll(&mut fds, Some(&left)) {
                Err(Errno::INTR) => continue,
                count => count?,
            };
            let [stopped, resized, input] = fds.map(|fd| !fd.revents().is_empty());
            if stopped {
                return Ok(Wait::Stop);
            }
            if resized && let Some(pipe) = self.resized {
                read(pipe, &mut [0; 64])?;
                return Ok(Wait::Resized);
            }
            if input {
                let mut bytes = vec![0; 4096];
                let count = match read(&stdin, &mut bytes) {
                    Err(Errno::INTR | Errno::AGAIN) => continue,
                    count => count?,
                };
                bytes.truncate(count);
                return Ok(if count == 0 {
                    Wait::Stop
                } else {
                    Wait::Bytes(bytes)
                });
            }
            if count == 0 {
                return Ok(Wait::Late);
            }
        }
    }

    pub fn print(&self, text: &str) -> Result<()> {
        let mut end = Instant::now() + self.patience;
        let mut stopped = self.stopped;
        let mut bytes = text.as_bytes();
        while !bytes.is_empty() {
            match write(&self.output, bytes) {
                Ok(count) => bytes = bytes.get(count..).unwrap_or_default(),
                Err(Errno::INTR) => {}
                Err(Errno::AGAIN) => {
                    let left = end.saturating_duration_since(Instant::now());
                    if left.is_zero() {
                        bail!("the terminal accepts nothing");
                    }
                    let mut fds = vec![PollFd::new(&self.output, PollFlags::OUT)];
                    fds.extend(stopped.map(|pipe| PollFd::new(pipe, PollFlags::IN)));
                    match poll(&mut fds, Some(&Timespec::try_from(left)?)) {
                        Ok(_) | Err(Errno::INTR) => {}
                        Err(error) => return Err(error.into()),
                    }
                    if fds.get(1).is_some_and(|fd| !fd.revents().is_empty()) {
                        stopped = None;
                        end = end.min(Instant::now() + LAST_PRINT_TIMEOUT);
                    }
                }
                Err(error) => return Err(error.into()),
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn locales() {
        for (locale, expected) in [
            ("en_GB.UTF-8", true),
            ("C.utf8", true),
            ("UTF-8", true),
            ("de_DE.ISO8859-1", false),
            ("C", false),
            ("", false),
        ] {
            assert_eq!(is_utf8(locale), expected, "{locale}");
        }
    }
}

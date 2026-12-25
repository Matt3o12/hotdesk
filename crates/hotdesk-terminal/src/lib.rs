//! Puts the user's terminal back in order.

use std::io::{IsTerminal, Write, stdin, stdout};

use rustix::{
    process::getpgrp,
    termios::{OptionalActions, Termios, tcgetattr, tcgetpgrp, tcsetattr},
};

/// Undoes what a program with a full-screen interface leaves behind if it cannot clean up
/// itself.
const RESET: &str = concat!(
    // The program may have stopped in the middle of a title or a link. This ends it.
    "\x1b\\",
    "\x1b[?1000l\x1b[?1002l\x1b[?1003l\x1b[?1006l", // mouse
    "\x1b[?1004l",                                  // focus events
    "\x1b[?2004l",                                  // bracketed paste
    "\x1b[?2026l",                                  // synchronized output
    "\x1b[<u\x1b[>4m",                              // extended keyboard protocols
    "\x1b[?1049l",                                  // alternate screen
    "\x1b[?25h\x1b[0m",                             // cursor and colours
    "\r\n",
);

/// The terminal's settings at the time of [`Terminal::save`].
#[derive(Debug)]
pub struct Terminal {
    /// Nothing if standard input is not a terminal.
    settings: Option<Termios>,
}

impl Terminal {
    pub fn save() -> Self {
        Self {
            settings: tcgetattr(stdin()).ok(),
        }
    }

    /// Whether the user sits at a terminal, for input as well as for output. If one of them is
    /// a pipe or a file, a terminal in between would change the data.
    pub fn is_interactive(&self) -> bool {
        self.settings.is_some() && stdout().is_terminal()
    }

    /// Brings back the saved settings.
    pub fn restore(&self) {
        // A process in the background would be stopped for this, and the terminal belongs to
        // someone else by then.
        if let Some(settings) = &self.settings
            && tcgetpgrp(stdin()).is_ok_and(|group| group == getpgrp())
        {
            let _ = tcsetattr(stdin(), OptionalActions::Now, settings);
        }
    }

    /// Also resets the screen, for a program that ended without doing so.
    pub fn reset(&self) {
        self.restore();
        if self.is_interactive() {
            let mut stdout = stdout();
            let _ = stdout.write_all(RESET.as_bytes());
            let _ = stdout.flush();
        }
    }
}

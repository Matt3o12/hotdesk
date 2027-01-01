//! Puts the user's terminal back in order.

use std::{
    env::var_os,
    io::{IsTerminal, Write, stdin, stdout},
};

use rustix::{
    process::getpgrp,
    termios::{OptionalActions, Termios, tcgetattr, tcgetpgrp, tcsetattr},
};

/// Ends whatever a program was in the middle of, without a change on the screen. CAN drops a sequence. Some terminals do not
/// know it inside of a string, such as a title, so this also ends one. The rest leaves old modes in which the terminal would
/// understand nothing else, or answer in another form: VT52 and 8-bit answers. If the program has told the terminal to
/// wait before it draws something, that ends too. At last, text goes to the screen again, and not to the status line, where
/// some terminals show nothing at all.
pub const GROUND: &str = "\x18\x1b\\\x1b<\x1b F\x1b[?2026l\x1b[0$}";

/// The same for Terminal.app. It would show the last character of sequences that have one such as "$" before it.
const APPLE_GROUND: &str = "\x1b\\\x1b[?2026l";

/// Undoes what a program with a full-screen interface leaves behind if it cannot clean up itself. Nothing on the main
/// screen changes, and the cursor stays where it was, but in a new line.
const RESET: &str = concat!(
    "\x1b]1337;FileEnd\x07", // text that belongs to a file in iTerm2
    // The same for text that is copied. Without the name of a copy, this ends it, and does not touch the clipboard.
    "\x1b]1337;Copy=3\x07",
    "\x1b]8;;\x1b\\",       // link
    "\x1b[?2004l",          // bracketed paste
    "\x1b>\x1b[<u\x1b[>4m", // the keypad and extended keyboard protocols
    // Alternate screen. Leaving it moves the cursor to the saved place, even if the program has already left it. Entering it
    // saves the right one. Saving the cursor in the usual way is not enough for tmux.
    "\x1b[?1049h\x1b[?1049l",
    "\x1b[<u", // each screen has its own settings for the protocol of kitty
    // The part of the window that scrolls, and its margins. This moves the cursor, so its place is saved.
    "\x1b7\x1b[r\x1b[?69l\x1b8",
    "\x1b(B\x0f",           // letters instead of lines
    "\x1b[2l\x1b[12h", // the keyboard is not locked, and the terminal does not show keys by itself
    "\x1b[4l\x1b[20l", // inserting, and new lines that also go to the first column
    "\x1b[?7h",        // wrapping
    "\x1b[?25h\x1b[0m\r\n", // cursor and colours
);

/// Reports of the mouse in the way of DEC
const NO_LOCATOR: &str = "\x1b[0'z";

fn reset(is_apple: bool) -> String {
    let modes = INPUT_MODES.map(|mode| format!("\x1b[?{mode}l")).concat();
    if is_apple {
        format!("{APPLE_GROUND}{RESET}{modes}")
    } else {
        format!("{GROUND}{RESET}{modes}{NO_LOCATOR}")
    }
}

/// It understands less than others.
pub fn is_apple_terminal() -> bool {
    var_os("TERM_PROGRAM").is_some_and(|name| name == "Apple_Terminal")
}

/// Modes in which the terminal sends what a shell or another ordinary program does not expect: other sequences for the
/// arrow keys, and reports about the mouse, the focus, the colours and the size of the window
pub const INPUT_MODES: [u16; 13] = [
    1,
    9,
    1000,
    1001,
    1002,
    1003,
    1004,
    1005,
    1006,
    1015,
    1016,
    2031,
    SIZE_REPORTS,
];

/// With this mode, the terminal reports the size of the window in its input. Some programs then ignore the signal.
pub const SIZE_REPORTS: u16 = 2048;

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
            let _ = stdout.write_all(reset(is_apple_terminal()).as_bytes());
            let _ = stdout.flush();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// It ends sequences such as `ESC [ 0 $ }` at the character before the last one, and shows that one.
    #[test]
    fn terminal_app_gets_nothing_that_it_would_show() {
        let is_shown = |text: &str| {
            text.split("\x1b[").skip(1).any(|sequence| {
                let end = sequence.find(|c: char| !matches!(c, '0'..='?'));
                end.and_then(|end| sequence.get(end..))
                    .is_some_and(|rest| rest.starts_with(|c| matches!(c, ' '..='/')))
            })
        };
        assert!(is_shown(&reset(false)));
        assert!(!is_shown(&reset(true)));
    }
}

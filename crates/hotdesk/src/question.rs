//! Questions to the user before a session starts.
//!
//! They go to standard error, because standard output can belong to a command in the VM.

use std::io::{BufRead, IsTerminal, Write, stderr, stdin};

use anyhow::{Context, Result, bail};
use hotdesk_notice::printable;
use rustix::termios::{QueueSelector, tcflush};

/// Where the user reads and types.
pub struct Terminal<'a> {
    input: &'a mut dyn BufRead,
    output: &'a mut dyn Write,
    /// Forgets what the user has typed before the question.
    discard: &'a dyn Fn(),
}

/// Runs this with the terminal, or returns nothing if nobody can answer there.
pub fn with_terminal<T>(ask: impl FnOnce(&mut Terminal) -> Result<T>) -> Option<Result<T>> {
    if !stdin().is_terminal() || !stderr().is_terminal() {
        return None;
    }
    // Reads one line at a time from a terminal, so nothing is taken away from the session.
    Some(ask(&mut Terminal {
        input: &mut stdin().lock(),
        output: &mut stderr(),
        // If this fails, the user still sees the question together with the answer.
        discard: &|| {
            let _ = tcflush(stdin(), QueueSelector::IFlush);
        },
    }))
}

impl Terminal<'_> {
    /// Repeats the question until the answer is one of the choices. An empty line is an error.
    /// The lines of the question can contain anything except for line breaks.
    pub fn choose<'c>(&mut self, question: &[String], choices: &[&'c str]) -> Result<&'c str> {
        (self.discard)();
        write!(self.output, "hotdesk: ")?;
        for line in question {
            writeln!(self.output, "{}", printable(line))?;
        }
        for (number, choice) in (1..).zip(choices) {
            writeln!(self.output, "  {number}  {}", printable(choice))?;
        }
        loop {
            write!(self.output, "Number: ")?;
            let answer = self.answer()?;
            if answer.is_empty() {
                bail!("nothing was chosen");
            }
            let number = answer.parse::<usize>().ok();
            if let Some(choice) = number.and_then(|number| choices.get(number.checked_sub(1)?)) {
                return Ok(choice);
            }
            writeln!(
                self.output,
                "Please type a number from 1 to {}, or only press Enter to stop",
                choices.len()
            )?;
        }
    }

    /// Everything except a clear yes means no.
    pub fn confirm(&mut self, question: &str) -> Result<bool> {
        (self.discard)();
        write!(self.output, "hotdesk: {} [y/N] ", printable(question))?;
        let answer = self.answer()?.to_ascii_lowercase();
        Ok(["y", "yes"].contains(&answer.as_str()))
    }

    fn answer(&mut self) -> Result<String> {
        self.output.flush()?;
        let mut line = String::new();
        let length = self
            .input
            .read_line(&mut line)
            .context("cannot read the answer")?;
        if length == 0 {
            // The user has pressed Ctrl-D, so the cursor is still in the same line.
            writeln!(self.output)?;
        }
        Ok(line.trim().to_owned())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ask<T>(input: &str, ask: impl FnOnce(&mut Terminal) -> T) -> (T, String) {
        let mut output = Vec::new();
        let result = ask(&mut Terminal {
            input: &mut input.as_bytes(),
            output: &mut output,
            discard: &|| {},
        });
        (result, String::from_utf8(output).unwrap())
    }

    #[test]
    fn a_choice_is_a_number() {
        let choose = |input: &str| {
            let (choice, output) = ask(input, |terminal| {
                terminal
                    .choose(&["Which\x1b one?".to_owned()], &["a", "b"])
                    .ok()
            });
            assert!(
                output.starts_with("hotdesk: Which\\u{1b} one?\n  1  a\n  2  b\nNumber: "),
                "{output}"
            );
            (choice, output.matches("Number: ").count())
        };
        assert_eq!(choose("2\n"), (Some("b"), 1));
        assert_eq!(choose(" 1 \n"), (Some("a"), 1));
        assert_eq!(choose("0\n3\n-1\na\n1\n"), (Some("a"), 5));
        for nothing in ["", "\n", "3\n"] {
            assert_eq!(choose(nothing).0, None, "{nothing:?}");
        }
    }

    #[test]
    fn only_yes_means_yes() {
        let confirm = |input: &str| ask(input, |terminal| terminal.confirm("Start?")).0.unwrap();
        for yes in ["y\n", "Y\n", "yes\n", " Yes \n"] {
            assert!(confirm(yes), "{yes:?}");
        }
        for no in ["", "\n", "n\n", "no\n", "ye\n", "yy\n", "1\n", "\ny\n"] {
            assert!(!confirm(no), "{no:?}");
        }
    }
}

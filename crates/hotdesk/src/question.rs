//! Questions to the user, before a session starts or something is deleted.
//!
//! They go to standard error, because standard output can belong to a command in the VM.

use std::io::{BufRead, IsTerminal, Write, stderr, stdin};

use anyhow::{Context, Result, bail};
use hotdesk_notice::{notice, printable};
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

/// Asks before something is deleted, and says so if the user does not want that. `hint` ends the message for somebody who
/// has no terminal.
pub fn confirm_deletion(question: &str, hint: &str) -> Result<bool> {
    let is_sure = with_terminal(|terminal| terminal.confirm(question)).with_context(|| {
        format!("nothing was deleted, because hotdesk asks before that and needs a terminal{hint}")
    })??;
    if !is_sure {
        notice("nothing was deleted");
    }
    Ok(is_sure)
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
        self.is_yes()
    }

    /// The same for a longer text, in which the user may have to scroll. Whatever is typed until the question is there does
    /// not count, because nobody has read the text by then.
    pub fn review(&mut self, text: &[String], question: &str) -> Result<bool> {
        write!(self.output, "hotdesk: ")?;
        for line in text {
            writeln!(self.output, "{}", printable(line))?;
        }
        write!(self.output, "{question} [y/N] ")?;
        self.output.flush()?;
        (self.discard)();
        self.is_yes()
    }

    fn is_yes(&mut self) -> Result<bool> {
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
    use std::{
        cell::RefCell,
        io::{self, Read},
    };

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
    fn a_text_comes_before_its_question() {
        let text = ["a\x1b".to_owned(), String::new()];
        let (answer, output) = ask("y\n", |terminal| terminal.review(&text, "Use it?"));
        assert!(answer.unwrap());
        assert_eq!(output, "hotdesk: a\\u{1b}\n\nUse it? [y/N] ");
        assert!(!ask("", |terminal| terminal.review(&text, "")).0.unwrap());
    }

    /// Writes down what happens, in this order.
    struct Recorder<'a>(&'a RefCell<Vec<&'static str>>, &'a [u8]);

    impl Write for Recorder<'_> {
        fn write(&mut self, text: &[u8]) -> io::Result<usize> {
            self.0.borrow_mut().push("shown");
            Ok(text.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            self.0.borrow_mut().push("flushed");
            Ok(())
        }
    }

    impl Read for Recorder<'_> {
        fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
            unreachable!("answers are lines")
        }
    }

    impl BufRead for Recorder<'_> {
        fn fill_buf(&mut self) -> io::Result<&[u8]> {
            self.0.borrow_mut().push("read");
            Ok(self.1)
        }

        fn consume(&mut self, _: usize) {}
    }

    #[test]
    fn what_is_typed_before_a_text_was_shown_does_not_count() {
        let events = RefCell::new(Vec::new());
        let answer = Terminal {
            input: &mut Recorder(&events, b"y\n"),
            output: &mut Recorder(&events, b""),
            discard: &|| events.borrow_mut().push("discarded"),
        }
        .review(&["a".to_owned()], "Use it?");
        assert!(answer.unwrap());
        let mut events = events.into_inner();
        events.dedup();
        assert_eq!(events, ["shown", "flushed", "discarded", "flushed", "read"]);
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

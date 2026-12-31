//! What `hotdesk doctor` has found, and how it looks.

use std::{
    fmt::Display,
    io::{Write, stdout},
};

use anyhow::{Error, Result};
use hotdesk_notice::printable;

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Status {
    Ok,
    /// Good to know, but not a mistake
    Info,
    /// A session starts, but maybe not as the user expects.
    Warning,
    /// Stops a session.
    Problem,
}

impl Status {
    pub fn name(self) -> &'static str {
        match self {
            Self::Ok => "ok",
            Self::Info => "info",
            Self::Warning => "warning",
            Self::Problem => "problem",
        }
    }
}

pub struct Line {
    pub status: Status,
    /// What it is about
    pub topic: String,
    pub text: String,
}

#[derive(Default)]
pub struct Report {
    pub lines: Vec<Line>,
    /// Counts each problem as often as it was found.
    pub found: usize,
    /// Shown as `~`, if it is known
    pub home: Option<String>,
}

impl Report {
    /// Several profiles can have the same problem. It is only shown once, for the one that it is worst for.
    pub fn add(&mut self, status: Status, topic: &str, text: impl Display) {
        let text = text.to_string();
        self.found += usize::from(status == Status::Problem);
        let is_same = |line: &&mut Line| line.status >= Status::Warning && line.text == text;
        if status >= Status::Warning
            && let Some(line) = self.lines.iter_mut().find(is_same)
        {
            line.status = line.status.max(status);
            return;
        }
        self.lines.push(Line {
            status,
            topic: topic.to_owned(),
            text,
        });
    }

    pub fn problem(&mut self, topic: &str, error: &Error) {
        self.add(Status::Problem, topic, format!("{error:#}"));
    }

    pub fn warnings(&mut self, topic: &str, warnings: impl IntoIterator<Item = String>) {
        for warning in warnings {
            self.add(Status::Warning, topic, warning);
        }
    }

    /// For what is the same in several profiles.
    pub fn hint_once(&mut self, topic: &str, text: &str) {
        if !self.lines.iter().any(|line| line.text == text) {
            self.add(Status::Info, topic, text);
        }
    }

    fn count(&self, status: Status) -> usize {
        let lines = self.lines.iter();
        lines.filter(|line| line.status == status).count()
    }

    fn show(&self) -> String {
        let topic = |line: &Line| printable(&line.topic);
        let widths = self.lines.iter().map(|line| topic(line).chars().count());
        let width = widths.max().unwrap_or_default();
        let mut shown = String::new();
        for line in &self.lines {
            // The text can have several lines, for example with a part of a file. None of them may look like another
            // result.
            let mut start = format!("{:7}  {:width$}", line.status.name(), topic(line));
            for text in line.text.lines() {
                let text = format!("{start}  {}", printable(&self.shorten(text)));
                shown.push_str(text.trim_end());
                shown.push('\n');
                start = " ".repeat(9 + width);
            }
        }
        let count = |status, name| match self.count(status) {
            0 => format!("no {name}s"),
            1 => format!("1 {name}"),
            count => format!("{count} {name}s"),
        };
        let problems = count(Status::Problem, "problem");
        let warnings = count(Status::Warning, "warning");
        format!("{shown}\n{problems}, {warnings}\n")
    }

    /// Writes `~` for the home folder at the start of each path.
    fn shorten(&self, text: &str) -> String {
        let Some(home) = &self.home else {
            return text.to_owned();
        };
        let mut shown = String::new();
        for (number, part) in text.split(&format!("{home}/")).enumerate() {
            if number > 0 {
                // It can also be in the middle of a longer path.
                let is_start = shown.is_empty() || shown.ends_with([' ', '\'', '"', '(']);
                shown.push_str(if is_start { "~" } else { home });
                shown.push('/');
            }
            shown.push_str(part);
        }
        shown
    }

    /// Prints everything. Returns whether there is no problem.
    pub fn finish(&self) -> Result<bool> {
        stdout().write_all(self.show().as_bytes())?;
        Ok(self.count(Status::Problem) == 0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use anyhow::anyhow;

    #[test]
    fn the_home_folder_is_short() {
        let report = Report {
            home: Some("/home/me".to_owned()),
            ..Report::default()
        };
        assert_eq!(
            report.shorten("/home/me/a in '/home/me/b' and /mnt/home/me/c, /home/me2/d"),
            "~/a in '~/b' and /mnt/home/me/c, /home/me2/d"
        );
        assert_eq!(Report::default().shorten("/a"), "/a");
    }

    #[test]
    fn nothing_can_look_like_another_result() {
        let mut report = Report::default();
        report.add(Status::Ok, "a", "fine");
        report.problem("b\x1b", &anyhow!("first\nok  \x1b[2J"));
        report.problem("c", &anyhow!("first\nok  \x1b[2J"));
        report.warnings("c", ["one".to_owned(), "two".to_owned()]);
        assert_eq!(
            report.show(),
            "ok       a        fine\n\
             problem  b\\u{1b}  first\n                  ok  \\u{1b}[2J\n\
             warning  c        one\n\
             warning  c        two\n\n1 problem, 2 warnings\n"
        );
        assert_eq!(report.found, 2);
    }
}

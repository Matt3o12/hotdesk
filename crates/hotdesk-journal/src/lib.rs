//! Reads the system log of a VM, the journal of systemd, from a program that runs there.
//!
//! An agent controls the VM, so everything that arrives can be wrong, endless or an attack on the terminal.

use std::{
    fmt::Write,
    io::{BufReader, Read},
    time::{Duration, SystemTime},
};

use hotdesk_log_view::{Line, Lines};
use hotdesk_notice::printable;
use humantime::format_rfc3339_millis;
use serde::Deserialize;
use serde_json::Value;

/// How many bytes of a message are shown
const MAX_MESSAGE: usize = 16 << 10;

/// An entry can need several bytes for each byte of its message.
const MAX_ENTRY: usize = 256 << 10;

/// The last second that has a date with four digits for the year
const MAX_TIME: Duration = Duration::from_secs(253_402_300_799);

/// Which part of the journal to read
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Part<'a> {
    All,
    /// Only this many of the last entries
    Last(usize),
    /// What comes from now on, until the VM ends
    New,
    /// The same, and what came after the entry with this cursor
    After(&'a str),
}

/// The command for a shell in the VM. Its output is for [`Journal`].
pub fn command(part: Part) -> String {
    let mut command = "exec journalctl --quiet --no-pager --all --output=json \
                       --output-fields=MESSAGE,PRIORITY,SYSLOG_IDENTIFIER,_COMM,_PID"
        .to_owned();
    // This cannot fail.
    let _ = match part {
        Part::All => Ok(()),
        Part::Last(count) => write!(command, " --lines={count}"),
        Part::New => write!(command, " --lines=0 --follow"),
        Part::After(cursor) => write!(command, " --after-cursor='{cursor}' --follow --no-tail"),
    };
    command
}

/// The entries that a program in the VM writes
pub struct Journal<R> {
    lines: Lines<BufReader<R>>,
    /// Of the last entry, for the next question
    cursor: Option<String>,
    /// The same, for one that cannot be read
    time: SystemTime,
}

#[derive(Deserialize)]
struct Entry {
    /// In microseconds since 1970
    #[serde(rename = "__REALTIME_TIMESTAMP")]
    time: String,
    #[serde(rename = "__CURSOR")]
    cursor: Option<String>,
    #[serde(rename = "MESSAGE")]
    message: Option<Value>,
    #[serde(rename = "PRIORITY")]
    priority: Option<Value>,
    #[serde(rename = "SYSLOG_IDENTIFIER")]
    identifier: Option<Value>,
    #[serde(rename = "_COMM")]
    program: Option<Value>,
    #[serde(rename = "_PID")]
    process: Option<Value>,
}

impl<R: Read> Journal<R> {
    pub fn new(output: R) -> Self {
        Self {
            lines: Lines::new(BufReader::new(output), MAX_ENTRY),
            cursor: None,
            time: SystemTime::UNIX_EPOCH,
        }
    }

    /// Where the last entry is. It is safe to use in a [`command`].
    pub fn cursor(&self) -> Option<&str> {
        self.cursor.as_deref()
    }

    fn read(&mut self, line: &[u8]) -> Option<Line> {
        let entry: Entry = serde_json::from_slice(line).ok()?;
        let since = Duration::from_micros(entry.time.parse().ok()?);
        let time = SystemTime::UNIX_EPOCH.checked_add(since.min(MAX_TIME))?;
        self.cursor = entry.cursor.filter(|cursor| is_cursor(cursor));
        self.time = time;

        let identifier = entry.identifier.or(entry.program).map(text);
        let process = entry.process.map(|process| format!("[{}]", text(process)));
        let source = identifier.unwrap_or_default() + &process.unwrap_or_default();
        let text = format!(
            "{} {:5} {}: {}",
            format_rfc3339_millis(time),
            level(entry.priority),
            short(&source, 200),
            short(&entry.message.map(text).unwrap_or_default(), MAX_MESSAGE)
        );
        Some(Line { time, text })
    }
}

impl<R: Read> Iterator for Journal<R> {
    type Item = Line;

    fn next(&mut self) -> Option<Line> {
        // When the VM is gone, this is the end.
        let line = self.lines.read().ok()??;
        Some(self.read(&line).unwrap_or_else(|| Line {
            time: self.time,
            text: "an entry cannot be read, or is too long".to_owned(),
        }))
    }
}

/// systemd writes letters, digits, `=` and `;`. Anything else could be a part of the command.
fn is_cursor(text: &str) -> bool {
    let is_expected = |c: char| c.is_ascii_alphanumeric() || matches!(c, '=' | ';');
    text.len() < 1000 && text.chars().all(is_expected)
}

/// In the words of hotdesk's own log
fn level(priority: Option<Value>) -> &'static str {
    match priority.map(text).as_deref() {
        Some("0" | "1" | "2" | "3") => "ERROR",
        Some("4") => "WARN",
        Some("7") => "DEBUG",
        _ => "INFO",
    }
}

/// A field is text, a list of bytes if it is no valid text, or a list of several values.
fn text(value: Value) -> String {
    match value {
        Value::String(text) => text,
        Value::Array(values) => {
            let bytes = values.iter().map(|value| value.as_u64()?.try_into().ok());
            match bytes.collect::<Option<Vec<u8>>>() {
                Some(bytes) => String::from_utf8_lossy(&bytes).into_owned(),
                // Only as deep as the entry itself is allowed to be
                None => values.into_iter().map(text).collect::<Vec<_>>().join(" "),
            }
        }
        value => value.to_string(),
    }
}

/// In one line, and safe to print
fn short(text: &str, max: usize) -> String {
    let text = printable(text);
    let (start, rest) = text.split_at(text.floor_char_boundary(max));
    if rest.is_empty() {
        return text;
    }
    format!("{start} [{} more bytes are left out]", rest.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shown(output: &[u8]) -> Vec<String> {
        Journal::new(output).map(|line| line.text).collect()
    }

    #[test]
    fn entries_look_like_those_of_hotdesk() {
        let output = r#"{"__REALTIME_TIMESTAMP":"1000500","__CURSOR":"s=a1;i=2","MESSAGE":"hi","PRIORITY":"4","SYSLOG_IDENTIFIER":"dockerd","_COMM":"x","_PID":"7"}
{"__REALTIME_TIMESTAMP":"2000000","MESSAGE":[104,105,255],"_COMM":"sh"}
{"__REALTIME_TIMESTAMP":"3000000","MESSAGE":["a","b"],"PRIORITY":["3","4"]}
{"__REALTIME_TIMESTAMP":"4000000","MESSAGE":null}
"#;
        assert_eq!(
            shown(output.as_bytes()),
            [
                "1970-01-01T00:00:01.000Z WARN  dockerd[7]: hi",
                "1970-01-01T00:00:02.000Z INFO  sh: hi\u{fffd}",
                "1970-01-01T00:00:03.000Z INFO  : a b",
                "1970-01-01T00:00:04.000Z INFO  : ",
            ]
        );
    }

    #[test]
    fn nothing_from_the_vm_does_harm() {
        let entry = |time: &str, name: &str, message: &str| {
            let entry = serde_json::json!({
                "__REALTIME_TIMESTAMP": time, "SYSLOG_IDENTIFIER": name, "MESSAGE": message,
                "__CURSOR": "'; rm -rf /; '",
            });
            format!("{entry}\n")
        };
        let long = "\x1b".repeat(MAX_MESSAGE);
        let huge = "a".repeat(2 * MAX_ENTRY);
        let output = [
            entry(
                "1",
                "a\nb",
                "\x1b]52;c;aGk=\x07\r\n1970-01-01 forged\u{202e}",
            ),
            entry(&u64::MAX.to_string(), "a", "future"),
            entry("-1", "a", "past"),
            "no JSON\n[]\n{}\n".to_owned(),
            "[".repeat(10_000) + "\n",
            entry("2", "a", &long),
            entry("3", "a", &huge),
            entry("4", &"a".repeat(1000), "end"),
            "no end".to_owned(),
        ]
        .concat();
        let mut journal = Journal::new(output.as_bytes());
        let lines: Vec<_> = journal.by_ref().map(|line| line.text).collect();
        assert_eq!(journal.cursor(), None);
        assert_eq!(lines.len(), 10);
        for line in &lines {
            assert!(line.len() < MAX_MESSAGE + 500 && !line.contains(char::is_control));
        }
        assert!(lines[0].contains(r"a\nb: \u{1b}]52;c;aGk=\u{7}\r\n1970-01-01 forged\u{202e}"));
        assert!(lines[1].starts_with("9999-12-31") && lines[1].ends_with("future"));
        for line in lines[2..7].iter().chain([&lines[8]]) {
            assert_eq!(line, "an entry cannot be read, or is too long");
        }
        assert!(lines[7].ends_with("more bytes are left out]"));
        assert!(lines[9].ends_with("left out]: end"));
    }

    #[test]
    fn the_next_question_starts_after_the_last_entry() {
        let output = "{\"__REALTIME_TIMESTAMP\":\"1\",\"__CURSOR\":\"s=a1;i=2f\"}\n";
        let mut journal = Journal::new(output.as_bytes());
        assert_eq!(journal.by_ref().count(), 1);
        let cursor = journal.cursor().unwrap();
        assert!(
            command(Part::After(cursor)).ends_with("--after-cursor='s=a1;i=2f' --follow --no-tail")
        );
        assert!(command(Part::Last(5)).ends_with(" --lines=5"));
        assert!(!command(Part::All).contains("--lines"));
    }
}

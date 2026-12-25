use std::{
    collections::VecDeque,
    io::{PipeReader, Read},
};

/// A line that the image writes once at each start.
const READY: &[u8] = b"@@HOTDESK-READY";
const PANIC: &[u8] = b"Kernel panic";

/// Enough to see why a VM did not start.
const KEEP: usize = 64 << 10;
/// The rest of a longer line is not examined.
const LONGEST_LINE: usize = 1 << 10;

/// What the VM and its process have written. It has to be read all the time, or the VM would
/// wait for it.
#[derive(Debug)]
pub struct Console {
    /// Nothing after the end of the output.
    reader: Option<PipeReader>,
    /// The end of the output since the VM was ready.
    log: VecDeque<u8>,
    /// The start of the line that is not complete yet.
    line: Vec<u8>,
    starts: u32,
    crashed: bool,
}

impl Console {
    pub fn new(reader: PipeReader) -> Self {
        Self {
            reader: Some(reader),
            log: VecDeque::new(),
            line: Vec::new(),
            starts: 0,
            crashed: false,
        }
    }

    pub fn reader(&self) -> Option<&PipeReader> {
        self.reader.as_ref()
    }

    /// The VM has started, and the host can connect to it.
    pub fn is_ready(&self) -> bool {
        self.starts > 0
    }

    /// The VM has started a second time.
    pub fn is_restarted(&self) -> bool {
        self.starts > 1
    }

    /// The kernel has given up.
    pub fn is_crashed(&self) -> bool {
        self.crashed
    }

    /// Blocks if there is nothing to read.
    pub fn read(&mut self) {
        let mut buffer = [0; 4096];
        let length = match &mut self.reader {
            Some(reader) => reader.read(&mut buffer).unwrap_or(0),
            None => 0,
        };
        if length == 0 {
            self.reader = None;
        }
        for part in buffer
            .get(..length)
            .unwrap_or_default()
            .split_inclusive(|byte| *byte == b'\n')
        {
            self.log.extend(part);
            let space = LONGEST_LINE.saturating_sub(self.line.len());
            self.line.extend(part.iter().take(space));
            if part.ends_with(b"\n") {
                self.examine_line();
                self.line.clear();
            }
        }
        let excess = self.log.len().saturating_sub(KEEP);
        self.log.drain(..excess);
    }

    fn examine_line(&mut self) {
        if self.line.trim_ascii() == READY {
            self.starts = self.starts.saturating_add(1);
            // What was written during a successful start does not explain later problems.
            self.log.clear();
        }
        if self.line.windows(PANIC.len()).any(|part| part == PANIC) {
            self.crashed = true;
        }
    }

    /// For the user, or empty. The VM must not be able to control the terminal with it, or to
    /// imitate messages of hotdesk. That is why it is indented.
    pub fn text(&self) -> String {
        let log: Vec<u8> = self.log.iter().copied().collect();
        String::from_utf8_lossy(&log)
            .chars()
            .filter(|c| *c == '\n' || is_visible(*c))
            .collect::<String>()
            .trim_matches('\n')
            .lines()
            .map(|line| format!("    {}", line.trim_end()))
            .collect::<Vec<_>>()
            .join("\n")
            .trim_end()
            .to_owned()
    }
}

/// Not for characters that control the terminal, change the direction of text or are invisible.
fn is_visible(c: char) -> bool {
    // The standard library only escapes these, and characters that are special in Rust.
    matches!(c, '\t' | '\'' | '"' | '\\') || c.escape_debug().len() == 1
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Write, pipe};

    /// Reads each part on its own.
    fn console(parts: &[&[u8]]) -> Console {
        let (reader, mut writer) = pipe().unwrap();
        let mut console = Console::new(reader);
        for part in parts {
            writer.write_all(part).unwrap();
            console.read();
        }
        console
    }

    #[test]
    fn finds_complete_lines() {
        assert!(console(&[b"error\r\n@@HOTDESK-READY\r\n"]).is_ready());
        assert!(!console(&[b"NOT @@HOTDESK-READY\r\n"]).is_ready());
        assert!(!console(&[b"@@HOTDESK-READY"]).is_ready());
        assert!(console(&[b"[1.0] Kernel panic - reason\r\n"]).is_crashed());
        assert!(!console(&[b"[1.0] Kernel panic - rea"]).is_crashed());
    }

    #[test]
    fn finds_lines_in_several_parts() {
        let console = console(&[b"a\n@@HOT", b"DESK-", b"READY\nKernel", b" panic\n"]);
        assert!(console.is_ready());
        assert!(!console.is_restarted());
        assert!(console.is_crashed());
    }

    #[test]
    fn notices_a_restart() {
        assert!(console(&[b"@@HOTDESK-READY\n", b"@@HOTDESK-READY\n"]).is_restarted());
    }

    #[test]
    fn a_line_without_end_does_not_hide_the_next() {
        let endless = [b'x'; 4096];
        let console = console(&[&endless, &endless, b"\n@@HOTDESK-READY\n"]);
        assert!(console.is_ready());
    }

    #[test]
    fn the_end_of_the_output_is_noticed() {
        let (reader, writer) = pipe().unwrap();
        drop(writer);
        let mut console = Console::new(reader);
        console.read();
        assert!(console.reader().is_none());
    }

    #[test]
    fn text_is_safe_to_print() {
        let log = "\x1b]0;title\x07a\r\nhotdesk:\t\"b\" \\ 'ä'\u{202e}\u{200b}\u{2066}\u{feff}\r\n";
        assert_eq!(
            console(&[log.as_bytes()]).text(),
            "    ]0;titlea\n    hotdesk:\t\"b\" \\ 'ä'"
        );
        assert_eq!(console(&[b"\r\n"]).text(), "");
    }

    #[test]
    fn only_the_end_is_kept() {
        let part = [b'x'; 4000];
        let console = console(&[part.as_slice(); KEEP / 4000 + 10]);
        assert_eq!(console.log.len(), KEEP);
    }
}

use std::{
    io::{BufRead, ErrorKind, Result},
    mem,
};

/// Reads lines that can come from anybody. What is too long for one is left out.
pub struct Lines<R> {
    reader: R,
    max: usize,
    /// The start of a line whose end is not there yet
    start: Vec<u8>,
}

impl<R: BufRead> Lines<R> {
    pub fn new(reader: R, max: usize) -> Self {
        Self {
            reader,
            max,
            start: Vec::new(),
        }
    }

    /// The next line without its end. Nothing if there is no complete one at the moment.
    pub fn read(&mut self) -> Result<Option<Vec<u8>>> {
        loop {
            let available = match self.reader.fill_buf() {
                Err(error) if error.kind() == ErrorKind::Interrupted => continue,
                available => available?,
            };
            if available.is_empty() {
                return Ok(None);
            }
            let end = available.iter().position(|byte| *byte == b'\n');
            let (part, _) = available.split_at(end.unwrap_or(available.len()));
            let free = self.max.saturating_sub(self.start.len());
            self.start.extend(part.iter().take(free));
            let used = part.len() + usize::from(end.is_some());
            self.reader.consume(used);
            if end.is_some() {
                return Ok(Some(mem::take(&mut self.start)));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufReader, Read, repeat};

    #[test]
    fn long_lines_are_cut_off() {
        let text = b"abc\n\nabcdefgh\nab\nrest";
        for capacity in [1, 3, 100] {
            let mut lines = Lines::new(BufReader::with_capacity(capacity, &text[..]), 4);
            for expected in ["abc", "", "abcd", "ab"] {
                assert_eq!(lines.read().unwrap().unwrap(), expected.as_bytes());
            }
            assert_eq!(lines.read().unwrap(), None);
        }
    }

    #[test]
    fn an_endless_line_takes_no_memory() {
        let endless = BufReader::new(repeat(b'a').take(50 << 20));
        let mut lines = Lines::new(endless, 100);
        assert_eq!(lines.read().unwrap(), None);
        assert_eq!(lines.start.len(), 100);
    }
}

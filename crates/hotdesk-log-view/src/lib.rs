//! Reads lines of several logs, and puts them in the order of their time.
//!
//! Nothing here keeps a whole log in memory.

mod lines;

use std::{
    collections::VecDeque,
    fs::File,
    io::{self, BufReader},
    iter::from_fn,
    path::Path,
    time::SystemTime,
};

use hotdesk_log_files::time_of;
use hotdesk_notice::printable;

pub use crate::lines::Lines;

/// Longer than any line that hotdesk writes to a file
const MAX_LINE: usize = 64 << 10;

/// One message, safe to print
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Line {
    pub time: SystemTime,
    pub text: String,
}

impl Line {
    /// With the name of its source in front of it
    #[must_use]
    pub fn tagged(self, tag: &str) -> Self {
        Self {
            text: format!("{tag} {}", self.text),
            ..self
        }
    }
}

/// The lines of a file. After the last one, there can be more later.
pub struct LogReader {
    lines: Lines<BufReader<File>>,
    /// Of the line before, for one that is damaged
    time: SystemTime,
}

impl LogReader {
    pub fn open(path: &Path) -> io::Result<Self> {
        Ok(Self {
            lines: Lines::new(BufReader::new(File::open(path)?), MAX_LINE),
            time: SystemTime::UNIX_EPOCH,
        })
    }
}

impl Iterator for LogReader {
    type Item = Line;

    fn next(&mut self) -> Option<Line> {
        // An error is like the end, because nothing more can be shown.
        let line = self.lines.read().ok()??;
        let text = printable(&String::from_utf8_lossy(&line));
        self.time = time_of(&text).unwrap_or(self.time);
        Some(Line {
            time: self.time,
            text,
        })
    }
}

/// All lines of these sources, the oldest one first. Those of one source keep their order.
pub fn merge<'a>(
    sources: Vec<Box<dyn Iterator<Item = Line> + 'a>>,
) -> impl Iterator<Item = Line> + 'a {
    let mut sources: Vec<_> = sources.into_iter().map(Iterator::peekable).collect();
    from_fn(move || {
        let heads = sources.iter_mut().enumerate();
        let heads = heads.filter_map(|(position, source)| Some((source.peek()?.time, position)));
        let (_, position) = heads.min()?;
        sources.get_mut(position)?.next()
    })
}

/// The last lines. There can be fewer.
pub fn last(lines: impl Iterator<Item = Line>, count: usize) -> VecDeque<Line> {
    let mut last = VecDeque::new();
    for line in lines {
        last.push_back(line);
        if last.len() > count {
            last.pop_front();
        }
    }
    last
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs::OpenOptions, io::Write, time::Duration};

    fn line(second: u64, text: &str) -> Line {
        Line {
            time: SystemTime::UNIX_EPOCH + Duration::from_secs(second),
            text: text.to_owned(),
        }
    }

    fn texts(lines: impl IntoIterator<Item = Line>) -> Vec<String> {
        lines.into_iter().map(|line| line.text).collect()
    }

    #[test]
    fn the_oldest_line_comes_first() {
        let sources = || -> Vec<Box<dyn Iterator<Item = Line>>> {
            vec![
                Box::new([line(1, "a"), line(5, "b"), line(4, "c")].into_iter()),
                Box::new([line(1, "d"), line(2, "e"), line(9, "f")].into_iter()),
                Box::new(std::iter::empty()),
            ]
        };
        assert_eq!(texts(merge(sources())), ["a", "d", "e", "b", "c", "f"]);
        assert_eq!(texts(last(merge(sources()), 2)), ["c", "f"]);
        assert_eq!(texts(last(merge(sources()), 0)), [""; 0]);
        assert_eq!(texts(last(merge(sources()), 100)).len(), 6);
    }

    #[test]
    fn a_file_can_grow() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("log");
        std::fs::write(
            &path,
            b"1970-01-01T00:00:07.000Z INFO one\nx\x1b[2J\xff\nha",
        )
        .unwrap();
        let mut log = LogReader::open(&path).unwrap();
        let first: Vec<_> = log.by_ref().collect();
        let seven = SystemTime::UNIX_EPOCH + Duration::from_secs(7);
        assert!(first.iter().all(|line| line.time == seven));
        assert_eq!(
            texts(first),
            ["1970-01-01T00:00:07.000Z INFO one", "x\\u{1b}[2J\u{fffd}"]
        );
        let mut file = OpenOptions::new().append(true).open(&path).unwrap();
        file.write_all(b"lf\nmore\n").unwrap();
        assert_eq!(texts(log), ["half", "more"]);
    }
}

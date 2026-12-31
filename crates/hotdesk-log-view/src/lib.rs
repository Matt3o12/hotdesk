//! Reads the lines of several logs, which are files of hotdesk and the journals of VMs, and puts them in the order of their
//! time.
//!
//! Both can contain what an agent has written. Only this crate can make a [`Line`], and its text is always safe to print.
//! Nothing here keeps a whole log in memory.

mod answer;
mod journal;
mod lines;

use std::{
    collections::VecDeque,
    fmt::{self, Display, Formatter},
    fs::File,
    io::{self, BufReader},
    iter::from_fn,
    path::Path,
    time::SystemTime,
};

use hotdesk_log_files::time_of;
use hotdesk_notice::printable;

use crate::lines::Lines;
pub use crate::{
    answer::{Answer, PATIENCE, ask},
    journal::Part,
};

/// Longer than any line that hotdesk writes to a file
const MAX_LINE: usize = 64 << 10;

/// One message, safe to print
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Line {
    time: SystemTime,
    text: String,
}

impl Line {
    /// Every line comes from here, so nothing else has to care about what is in it.
    fn new(time: SystemTime, text: &str) -> Self {
        Self {
            time,
            text: printable(text),
        }
    }

    /// With the name of its source in front of it, if there is one
    #[must_use]
    pub fn tagged(self, tag: Option<&str>) -> Self {
        match tag {
            Some(tag) => Self {
                text: format!("{} {}", printable(tag), self.text),
                ..self
            },
            None => self,
        }
    }
}

impl Display for Line {
    fn fmt(&self, formatter: &mut Formatter) -> fmt::Result {
        formatter.write_str(&self.text)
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
        let text = String::from_utf8_lossy(&line);
        self.time = time_of(&text).unwrap_or(self.time);
        Some(Line::new(self.time, &text))
    }
}

/// Lines in the order in which somebody has written them
pub type Source<'a> = Box<dyn Iterator<Item = Line> + 'a>;

/// All lines of these sources, the oldest one first. Those of one source keep their order.
pub fn merge(sources: Vec<Source<'_>>) -> impl Iterator<Item = Line> {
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
        Line::new(SystemTime::UNIX_EPOCH + Duration::from_secs(second), text)
    }

    fn texts(lines: impl IntoIterator<Item = Line>) -> Vec<String> {
        lines.into_iter().map(|line| line.text).collect()
    }

    #[test]
    fn the_oldest_line_comes_first() {
        let sources = || -> Vec<Source> {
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
    fn a_line_can_say_where_it_comes_from() {
        assert_eq!(line(1, "a").tagged(Some("b\n")).to_string(), "b\\n a");
        assert_eq!(line(1, "a").tagged(None), line(1, "a"));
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

//! Reads files with hotdesk's log while others write, rename and delete them.

use std::{
    collections::HashSet,
    fs::File,
    io::{BufReader, ErrorKind},
    os::unix::fs::MetadataExt,
    path::PathBuf,
    time::SystemTime,
};

use anyhow::{Context, Result};
use hotdesk_log_files::time_of;

use crate::{Line, Source, lines::Lines, tagged};

/// Longer than any line that hotdesk writes to a file
const MAX_LINE: usize = 64 << 10;

/// Several files. Each of them is opened once, whatever it is called later, and read until its end again and again.
#[derive(Default)]
pub struct LogReaders {
    /// With what stands in front of the lines
    readers: Vec<(Option<String>, LogReader)>,
    known: HashSet<(u64, u64)>,
}

impl LogReaders {
    pub fn count(&self) -> usize {
        self.readers.len()
    }

    /// Opens those that are new, each with what stands in front of its lines.
    pub fn add_new(&mut self, files: Vec<(Option<String>, PathBuf)>) -> Result<()> {
        for (tag, path) in files {
            let file = match File::open(&path) {
                // It was deleted or got another name a moment ago.
                Err(error) if error.kind() == ErrorKind::NotFound => continue,
                file => file.with_context(|| format!("cannot read {}", path.display()))?,
            };
            let metadata = file.metadata()?;
            if self.known.insert((metadata.dev(), metadata.ino())) {
                self.readers.push((tag, LogReader::new(file)));
            }
        }
        Ok(())
    }

    /// What is new in each of the files
    pub fn sources(&mut self) -> impl Iterator<Item = Source<'_>> {
        let readers = self.readers.iter_mut();
        readers.map(|(tag, reader)| tagged(reader, tag.as_deref()))
    }
}

/// The lines of a file. After the last one, there can be more later.
struct LogReader {
    lines: Lines<BufReader<File>>,
    /// Of the line before, for one that is damaged
    time: SystemTime,
}

impl LogReader {
    fn new(file: File) -> Self {
        Self {
            lines: Lines::new(BufReader::new(file), MAX_LINE),
            time: SystemTime::UNIX_EPOCH,
        }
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        fs::{self, OpenOptions},
        io::Write,
        time::Duration,
    };

    fn texts(lines: impl IntoIterator<Item = Line>) -> Vec<String> {
        lines.into_iter().map(|line| line.text).collect()
    }

    #[test]
    fn each_file_is_read_once() {
        let folder = tempfile::tempdir().unwrap();
        let path = |name: &str| folder.path().join(name);
        let mut readers = LogReaders::default();
        let mut new = |names: &[&str]| {
            let files = names
                .iter()
                .map(|name| (Some((*name).to_owned()), path(name)));
            readers.add_new(files.collect()).unwrap();
            texts(readers.sources().flatten())
        };
        fs::write(path("a"), "one\n").unwrap();
        assert_eq!(new(&["a", "deleted"]), ["a one"]);
        // The session gets another name, and another one takes the old name.
        fs::rename(path("a"), path("b")).unwrap();
        fs::write(path("a"), "two\n").unwrap();
        assert_eq!(new(&["a", "b"]), ["a two"]);
        assert_eq!(new(&["a", "b"]), [""; 0]);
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
        let mut log = LogReader::new(File::open(&path).unwrap());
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

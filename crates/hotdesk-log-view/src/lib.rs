//! Reads the lines of several logs, which are files of hotdesk and the journals of VMs, and puts them in the order of their
//! time.
//!
//! Both can contain what an agent has written. Only this crate can make a [`Line`], and its text is always safe to print.
//! Nothing here keeps a whole log in memory.

mod answer;
mod files;
mod journal;
mod lines;

use std::{
    collections::VecDeque,
    fmt::{self, Display, Formatter},
    iter::from_fn,
    time::SystemTime,
};

use hotdesk_notice::printable;

pub use crate::{
    answer::{Answer, PATIENCE, ask},
    files::LogReaders,
    journal::Part,
};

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
    fn tagged(self, tag: Option<&str>) -> Self {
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

/// Lines in the order in which somebody has written them
pub type Source<'a> = Box<dyn Iterator<Item = Line> + 'a>;

/// Each line gets this in front of it, if there is something.
pub fn tagged<'a>(lines: impl Iterator<Item = Line> + 'a, tag: Option<&'a str>) -> Source<'a> {
    Box::new(lines.map(move |line| line.tagged(tag)))
}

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
    use std::time::Duration;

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
}

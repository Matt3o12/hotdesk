//! The dialog as lines of text. What it is about can come from an agent, so that must not be able to look like something
//! else.

use unicode_normalization::UnicodeNormalization;

use crate::Dialog;

/// Without the frame. The dialog is as wide as in the specs, unless something is longer.
const MIN_WIDTH: usize = 42;
const MAX_WIDTH: usize = 94;

/// The frame and the space next to it, on both sides
pub const FRAME: usize = 6;

/// With less, even short words would be cut into pieces.
const MIN_COLUMNS: usize = 20;

const KEY_GAP: &str = "          ";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Style {
    Title,
    Subject,
    Plain,
    /// What the keys do. It only appears once they count, but it has its place from the start.
    Keys,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Layout {
    /// Between the frame and the space next to it
    pub width: usize,
    pub lines: Vec<(Style, String)>,
    /// If not everything fits, there is no frame, and the user cannot agree.
    pub fits: bool,
}

impl Layout {
    pub fn new(dialog: &Dialog, rows: usize, columns: usize, is_unicode: bool) -> Self {
        let available = columns.saturating_sub(FRAME).min(MAX_WIDTH);
        for is_airy in [true, false] {
            let lines = lines(dialog, usize::MAX, is_airy, is_unicode);
            let natural = lines.iter().map(|(_, line)| width(line)).max();
            let width = natural.unwrap_or(0).max(MIN_WIDTH).min(available);
            let lines = self::lines(dialog, width, is_airy, is_unicode);
            if columns >= MIN_COLUMNS && lines.len() + 2 <= rows {
                return Self {
                    width,
                    lines,
                    fits: true,
                };
            }
        }
        let mut lines = Vec::new();
        for (style, text) in [
            (Style::Title, "The window is too small for a dialog."),
            (Style::Keys, "Any key cancels."),
        ] {
            let wrapped = words(text, columns.max(1));
            lines.extend(wrapped.into_iter().map(|line| (style, line)));
        }
        lines.truncate(rows.max(1));
        Self {
            width: columns,
            lines,
            fits: false,
        }
    }
}

fn lines(dialog: &Dialog, width: usize, is_airy: bool, is_unicode: bool) -> Vec<(Style, String)> {
    let mut parts = vec![(Style::Title, words(&dialog.title, width))];
    for subject in &dialog.subjects {
        let mut lines = pieces(&visible(&subject.name, is_unicode), width);
        if !subject.details.is_empty() {
            lines.extend(words(&subject.details, width));
        }
        parts.push((Style::Subject, lines));
    }
    parts.push((Style::Plain, words(&dialog.text, width)));
    parts.push((Style::Keys, keys(dialog, width)));

    let empty = || (Style::Plain, String::new());
    let mut result = Vec::new();
    for (style, lines) in parts {
        if is_airy {
            result.push(empty());
        }
        result.extend(lines.into_iter().map(|line| (style, line)));
    }
    if is_airy {
        result.push(empty());
    }
    result
}

/// In one line if there is enough space
fn keys(dialog: &Dialog, width: usize) -> Vec<String> {
    let choices = dialog.choices.iter();
    let mut keys: Vec<_> = choices
        .map(|choice| format!("{}  {}", choice.key, choice.meaning))
        .collect();
    keys.push(format!("any other key  {}", dialog.otherwise));
    let line = keys.join(KEY_GAP);
    if line.len() <= width {
        vec![line]
    } else {
        keys.iter().flat_map(|key| words(key, width)).collect()
    }
}

/// Letters, digits and ASCII. Everything else has its number instead, for example what changes the direction or is
/// invisible. So do letters that are written from right to left, because some terminals reorder what is around them, and
/// spaces that nobody would see.
fn visible(name: &str, is_unicode: bool) -> String {
    let mut result = String::new();
    let mut characters = name.nfc().peekable();
    let mut previous = ' ';
    while let Some(character) = characters.next() {
        let is_plain = match character {
            ' ' => previous != ' ' && characters.peek().is_some(),
            '\\' => false,
            '!'..='~' => true,
            _ => {
                is_unicode
                    && character > '\u{9f}'
                    && character.is_alphanumeric()
                    && !is_right_to_left(character)
                    && !is_blank(character)
            }
        };
        if is_plain {
            result.push(character);
        } else if character == '\\' {
            result.push_str("\\\\");
        } else {
            result.extend(character.escape_unicode());
        }
        previous = character;
    }
    result
}

fn is_right_to_left(character: char) -> bool {
    matches!(u32::from(character), 0x590..=0x8ff | 0xfb1d..=0xfdff | 0xfe70..=0xfeff | 0x10800..=0x10fff | 0x1e800..=0x1efff)
}

/// Letters that nobody would see: the fillers for Hangul and Khitan, vowels of Khmer, and blank hieroglyphs
fn is_blank(character: char) -> bool {
    matches!(
        u32::from(character),
        0x115f | 0x1160 | 0x17b4 | 0x17b5 | 0x3164 | 0xffa0 | 0x13441 | 0x13442 | 0x16fe4
    )
}

/// Terminals do not agree on how wide some characters are, so everything that is not ASCII counts as two.
fn width(text: &str) -> usize {
    text.chars().map(|c| if c.is_ascii() { 1 } else { 2 }).sum()
}

/// Splits anywhere, and leaves nothing out.
fn pieces(text: &str, limit: usize) -> Vec<String> {
    let mut lines = Vec::new();
    let mut line = String::new();
    let mut used = 0;
    for character in text.chars() {
        let needed = if character.is_ascii() { 1 } else { 2 };
        if used + needed > limit && !line.is_empty() {
            lines.push(std::mem::take(&mut line));
            used = 0;
        }
        line.push(character);
        used += needed;
    }
    lines.push(line);
    lines
}

/// Splits between words, as long as they are not longer than a line.
fn words(text: &str, limit: usize) -> Vec<String> {
    let mut lines: Vec<String> = Vec::new();
    // Two spaces belong between a key and its meaning.
    if width(text) <= limit {
        return vec![text.to_owned()];
    }
    for word in text.split_whitespace() {
        match lines.last_mut() {
            Some(line) if width(line) + 1 + width(word) <= limit => {
                line.push(' ');
                line.push_str(word);
            }
            _ => lines.extend(pieces(word, limit)),
        }
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Choice, Subject};
    use std::time::Duration;

    fn dialog(names: &[&str]) -> Dialog {
        let subject = |name: &&str| Subject {
            name: (*name).to_owned(),
            details: "1.2 MB".to_owned(),
        };
        Dialog {
            title: "Paste this file into the VM?".to_owned(),
            subjects: names.iter().map(subject).collect(),
            text: "The agent will be able to read it.".to_owned(),
            choices: vec![Choice {
                key: 'y',
                meaning: "paste",
            }],
            otherwise: "cancel",
            delay: Duration::ZERO,
            limit: Duration::ZERO,
        }
    }

    #[test]
    fn untrusted_names() {
        let visible = |name: &str| super::visible(name, true);
        assert_eq!(visible("/a/Büro b.pdf"), "/a/Büro b.pdf");
        // As macOS may store it: with a separate mark
        assert_eq!(visible("/a/Bu\u{308}ro"), "/a/Büro");
        assert_eq!(visible("/a\x1b[2J\n"), "/a\\u{1b}[2J\\u{a}");
        assert_eq!(
            visible("a\u{202e}b\u{200b}\u{a0}"),
            "a\\u{202e}b\\u{200b}\\u{a0}"
        );
        assert_eq!(visible("א"), "\\u{5d0}");
        for blank in [
            '\u{115f}',
            '\u{1160}',
            '\u{3164}',
            '\u{ffa0}',
            '\u{13441}',
            '\u{13442}',
        ] {
            let expected = format!("a{}b", blank.escape_unicode());
            assert_eq!(visible(&format!("a{blank}b")), expected);
        }
        assert_eq!(visible("한글"), "한글");
        assert_eq!(visible("\\u{a}"), "\\\\u{a}");
        assert_eq!(visible("/a  b "), "/a \\u{20}b\\u{20}");
        assert_eq!(super::visible("/ü", false), "/\\u{fc}");
    }

    #[test]
    fn the_dialog_of_the_specs() {
        let dialog = dialog(&["/Users/you/Documents/report.pdf"]);
        let layout = Layout::new(&dialog, 24, 80, true);
        let lines: Vec<_> = layout.lines.iter().map(|(_, line)| line.as_str()).collect();
        assert_eq!(
            lines,
            [
                "",
                "Paste this file into the VM?",
                "",
                "/Users/you/Documents/report.pdf",
                "1.2 MB",
                "",
                "The agent will be able to read it.",
                "",
                "y  paste          any other key  cancel",
                "",
            ]
        );
        assert_eq!((layout.width, layout.fits), (42, true));
        // Without the empty lines
        let small = Layout::new(&dialog, 7, 46, true);
        assert_eq!((small.lines.len(), small.fits), (5, true));
        assert!(!Layout::new(&dialog, 6, 46, true).fits);
    }

    #[test]
    fn nothing_is_cut_off() {
        let long = "/ä界".repeat(100);
        let dialog = dialog(&[&long, "/other/file"]);
        let mut found = [false; 2];
        for rows in [1, 5, 14, 24, 60, 200] {
            for columns in [1, 19, 20, 46, 80, 300] {
                let layout = Layout::new(&dialog, rows, columns, true);
                let lines = &layout.lines;
                assert!(lines.len() <= rows);
                assert!(lines.iter().all(|(_, line)| width(line) <= columns));
                let subjects = lines.iter().filter(|(style, _)| *style == Style::Subject);
                let shown: String = subjects.map(|(_, line)| line.as_str()).collect();
                let all = format!("{long}1.2 MB/other/file1.2 MB");
                assert_eq!(layout.fits, shown == all, "{rows} {columns}");
                assert_eq!(layout.fits, !shown.is_empty());
                if let Some(found) = found.get_mut(usize::from(layout.fits)) {
                    *found = true;
                }
            }
        }
        assert_eq!(found, [true; 2]);
    }
}

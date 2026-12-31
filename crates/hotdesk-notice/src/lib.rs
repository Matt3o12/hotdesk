//! Messages for the user that are safe to print.
//!
//! They often contain names of files, which an agent may have chosen. Those must not control the
//! terminal, or look like another message of hotdesk.

use std::{
    fmt::Display,
    io::{Write, stderr},
    path::{Path, PathBuf},
};

use unicode_normalization::char::is_combining_mark;

/// Tells the user something while hotdesk goes on.
pub fn notice(message: impl Display) {
    let message = printable(&message.to_string());
    let _ = writeln!(stderr(), "hotdesk: {message}");
}

/// The same with more lines below the message.
pub fn notice_with(message: impl Display, lines: &[String]) {
    notice(message);
    for line in lines {
        let _ = writeln!(stderr(), "{}", printable(line));
    }
}

/// Says why hotdesk ends. This can have several lines. All but the first one are indented, so that none of them looks like
/// another message, whatever is in it.
pub fn error(message: impl Display) {
    let _ = writeln!(stderr(), "hotdesk: {}", indented(&message.to_string()));
}

fn indented(message: &str) -> String {
    escape(message, |c| matches!(c, '\n' | '\t')).replace('\n', "\n  ")
}

/// Text for one line of output, for example the name of a file. Text that has gone through this stays the same.
pub fn printable(text: &str) -> String {
    escape(text, |_| false)
}

/// The same for text that can be very long. Says how much is missing after the first `max` bytes.
pub fn printable_start(text: &str, max: usize) -> String {
    let text = printable(text);
    let (start, rest) = text.split_at(text.floor_char_boundary(max));
    if rest.is_empty() {
        return text;
    }
    format!("{start} [{} more bytes are left out]", rest.len())
}

/// A path as a person would write it, with `~` for the home folder.
pub fn in_home(path: &Path, home: &Path) -> PathBuf {
    match path.strip_prefix(home) {
        // Without this, there would be a slash at the end.
        Ok(rest) if rest.as_os_str().is_empty() => "~".into(),
        Ok(rest) => Path::new("~").join(rest),
        Err(_) => path.to_owned(),
    }
}

/// The same for one line of output
pub fn short(path: &Path, home: &Path) -> String {
    printable(&in_home(path, home).display().to_string())
}

/// A size as the Finder counts it, but without a space, so that tables are narrow. It is never more than the real one.
pub fn size(bytes: u64) -> String {
    in_units(bytes, 1000)
}

/// The same for memory, in the units of its setting: "8G" there is "8GB" here.
pub fn memory_size(bytes: u64) -> String {
    in_units(bytes, 1024).replace(".0", "")
}

/// Each unit has `step` of the one before.
fn in_units(bytes: u64, step: u64) -> String {
    let (mut unit, mut name) = (1, "B");
    for next in ["kB", "MB", "GB", "TB"] {
        if bytes / unit < step {
            break;
        }
        (unit, name) = (unit * step, next);
    }
    if unit == 1 {
        return format!("{bytes}{name}");
    }
    format!("{}.{}{name}", bytes / unit, bytes % unit * 10 / unit)
}

/// Not for characters that control the terminal, change the direction of text or are invisible.
pub fn is_visible(c: char) -> bool {
    // The standard library only escapes these, characters that are special in Rust, and accents that are apart from their
    // letter. File names on macOS often have those, and many languages cannot be written without such marks.
    matches!(c, '\'' | '"' | '\\')
        || !is_blank(c) && (is_combining_mark(c) || c.escape_debug().next() != Some('\\'))
}

/// Characters that Unicode counts as letters, accents or symbols, but that nobody sees. These are the ones that programs
/// ignore if they do not know them (`Default_Ignorable_Code_Point`), and some that are only empty space.
pub fn is_blank(c: char) -> bool {
    matches!(c,
        '\u{34f}' | '\u{115f}' | '\u{1160}' | '\u{17b4}' | '\u{17b5}' | '\u{180b}'..='\u{180f}'
        | '\u{2800}' | '\u{3164}' | '\u{fe00}'..='\u{fe0f}' | '\u{ffa0}' | '\u{fff0}'..='\u{fff8}'
        | '\u{13441}' | '\u{13442}' | '\u{16fe4}' | '\u{1d159}' | '\u{e0000}'..='\u{e0fff}'
    )
}

fn escape(text: &str, is_kept: impl Fn(char) -> bool) -> String {
    let mut escaped = String::new();
    for c in text.chars() {
        if is_visible(c) || is_kept(c) {
            escaped.push(c);
        } else {
            escaped.extend(c.escape_default());
        }
    }
    escaped
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_are_short() {
        for (bytes, expected) in [
            (0, "0B"),
            (999, "999B"),
            (4096, "4.0kB"),
            (999_999, "999.9kB"),
            (1_250_000, "1.2MB"),
            (12_345_678_901, "12.3GB"),
            (2_000_000_000_000, "2.0TB"),
        ] {
            assert_eq!(size(bytes), expected);
        }
    }

    #[test]
    fn sizes_of_memory_are_like_the_setting() {
        const GIB: u64 = 1 << 30;
        for (bytes, expected) in [
            (0, "0B"),
            (512 << 20, "512MB"),
            (GIB - 1, "1023.9MB"),
            (GIB, "1GB"),
            (3 * GIB / 2, "1.5GB"),
            (8 * GIB - 1, "7.9GB"),
            (8 * GIB, "8GB"),
            (20 * GIB, "20GB"),
            (u64::MAX, "16777215.9TB"),
        ] {
            assert_eq!(memory_size(bytes), expected);
        }
    }

    #[test]
    fn paths_are_short_and_visible() {
        let home = Path::new("/home/me");
        for (path, expected) in [
            ("/home/me", "~"),
            ("/home/me/a", "~/a"),
            ("/home/meyer", "/home/meyer"),
            ("/a\x1b", "/a\\u{1b}"),
        ] {
            assert_eq!(short(Path::new(path), home), expected);
        }
    }

    #[test]
    fn nothing_is_escaped_twice() {
        for text in ["a\x1b[2J\n\u{202e}", "\\u{1b}", "'a' \"b\""] {
            let once = printable(text);
            assert_eq!(printable(&once), once);
        }
    }

    #[test]
    fn long_text_is_cut_off() {
        assert_eq!(printable_start("aä", 3), "aä");
        assert_eq!(printable_start("aä\n", 2), "a [4 more bytes are left out]");
    }

    #[test]
    fn only_visible_characters_are_printed() {
        let plain = "a \"b\" \\ 'ä' a\u{308} 日本 हिन्दी ที่ שָׁלוֹם";
        assert_eq!(escape(plain, |_| false), plain);
        assert_eq!(
            escape(
                "\x1b]52;c;aGk=\x07\r\nhotdesk:\t\u{9b}\u{202e}\u{200b}\u{e0041}",
                |_| false
            ),
            "\\u{1b}]52;c;aGk=\\u{7}\\r\\nhotdesk:\\t\\u{9b}\\u{202e}\\u{200b}\\u{e0041}"
        );
        assert_eq!(escape("a\n\x1b", |c| c == '\n'), "a\n\\u{1b}");
    }

    #[test]
    fn a_line_of_an_error_does_not_look_like_a_message() {
        let error = indented("a\nhotdesk: b\r\n  1 | c");
        assert_eq!(error, "a\n  hotdesk: b\\r\n    1 | c");
    }

    #[test]
    fn what_looks_blank_is_not_visible() {
        assert!(is_visible(' '));
        let spaces = "\u{a0}\u{1680}\u{2000}\u{2003}\u{200a}\u{202f}\u{205f}\u{3000}";
        let letters = "\u{115f}\u{1160}\u{17b4}\u{3164}\u{ffa0}";
        let others =
            "\u{2800}\u{34f}\u{ad}\u{200d}\u{2060}\u{feff}\u{fe0f}\u{180b}\u{1d159}\u{e0100}";
        for c in [spaces, letters, others].concat().chars() {
            assert!(!is_visible(c), "{c:?}");
        }
        // Those next to them
        assert!("\u{2801}\u{1161}\u{3163}\u{ffa1}".chars().all(is_visible));
    }
}

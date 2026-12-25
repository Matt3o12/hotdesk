//! Messages for the user that are safe to print.
//!
//! They often contain names of files, which an agent may have chosen. Those must not control the
//! terminal, or look like another message of hotdesk.

use std::{
    fmt::Display,
    io::{Write, stderr},
};

/// Tells the user something while hotdesk goes on.
pub fn notice(message: impl Display) {
    let message = printable(&message.to_string());
    let _ = writeln!(stderr(), "hotdesk: {message}");
}

/// Says why hotdesk ends. This can have several lines.
pub fn error(message: impl Display) {
    let message = escape(&message.to_string(), |c| matches!(c, '\n' | '\t'));
    let _ = writeln!(stderr(), "hotdesk: {message}");
}

/// Text for one line of output, for example the name of a file.
pub fn printable(text: &str) -> String {
    escape(text, |_| false)
}

/// Not for characters that control the terminal, change the direction of text or are invisible.
pub fn is_visible(c: char) -> bool {
    // The standard library only escapes these, and characters that are special in Rust. It also
    // escapes accents, unless they follow a letter. File names on macOS often have them separately.
    matches!(c, '\'' | '"' | '\\')
        || String::from_iter(['a', c]).escape_debug().nth(1) != Some('\\')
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
    fn only_visible_characters_are_printed() {
        let plain = "a \"b\" \\ 'ä' a\u{308} 日本";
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
}

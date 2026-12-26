//! Text that hotdesk types: names for the copies of files in the VM, and messages.

use unicode_normalization::UnicodeNormalization;

/// File systems allow 255 bytes.
const MAX: usize = 200;
/// Longer ones are no extension.
const MAX_EXTENSION: usize = 16;

/// A name of only letters, digits, `.`, `-` and `_`. So it cannot press keys, lead to another folder, or need quotes,
/// whatever program it is typed into.
pub fn safe(name: &str) -> String {
    // macOS often separates letters from their accents, which would be replaced.
    let name: String = name
        .nfc()
        .map(|c| match c {
            '.' | '-' | '_' => c,
            c if c.is_alphanumeric() => c,
            _ => '_',
        })
        .collect();
    // Not hidden, and not like an option
    let name = name.trim_start_matches(['.', '-']);
    let (stem, extension) = match name.rsplit_once('.') {
        Some((stem, extension)) if extension.len() <= MAX_EXTENSION => (stem, extension),
        _ => (name, ""),
    };
    let mut short = String::new();
    for c in stem.chars() {
        if short.len() + c.len_utf8() > MAX {
            break;
        }
        short.push(c);
    }
    if short.is_empty() {
        short.push_str("file");
    }
    if !extension.is_empty() {
        short.push('.');
        short.push_str(extension);
    }
    short
}

/// A message in quotes, which is a single word for a shell and cannot do anything there, wherever it is in a line.
pub fn quoted(message: &str) -> String {
    let message: String = message
        .chars()
        .map(|c| match c {
            ' ' | '.' | ',' | ':' | '-' | '_' => c,
            c if c.is_alphanumeric() => c,
            _ => '_',
        })
        .collect();
    format!("'[hotdesk: {message}]'")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names() {
        for (name, expected) in [
            ("report.pdf", "report.pdf"),
            ("My report (2).pdf", "My_report__2_.pdf"),
            ("u\u{308}ber 日本.txt", "über_日本.txt"),
            ("..", "file"),
            ("", "file"),
            (".env", "env"),
            ("-rf", "rf"),
            ("../../etc/passwd", "_.._etc_passwd"),
            ("a\r\nb\x1b[201~\x03.sh", "a__b__201__.sh"),
            ("$(id)'\"`;&|.x", "__id_______.x"),
            ("a\u{202e}fdp.exe", "a_fdp.exe"),
            ("a\u{9b}b\u{200b}", "a_b_"),
        ] {
            assert_eq!(safe(name), expected, "{name:?}");
        }
        let long = safe(&format!("{}.pdf", "日".repeat(300)));
        assert!(long.len() < 255 && long.ends_with("日.pdf"), "{long}");
        assert!(safe(&"a.".repeat(500)).len() < 255);
    }

    #[test]
    fn messages_are_one_harmless_word() {
        assert_eq!(
            quoted("a.pdf is too large"),
            "'[hotdesk: a.pdf is too large]'"
        );
        assert_eq!(
            quoted("'; touch x; echo '\n\x1b[201~$(x)`x`"),
            "'[hotdesk: __ touch x_ echo ____201___x__x_]'"
        );
    }
}

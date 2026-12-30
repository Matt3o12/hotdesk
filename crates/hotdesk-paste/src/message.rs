//! What hotdesk types for the user instead of a path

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

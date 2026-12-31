//! Text for the scripts in rules, and for every other command that a shell in the VM reads.

use std::{
    ffi::{OsStr, OsString},
    os::unix::ffi::{OsStrExt, OsStringExt},
};

/// Quotes a string so that a POSIX shell reads it as a single, unchanged word.
pub fn quote(text: &OsStr) -> OsString {
    let mut result = vec![b'\''];
    for byte in text.as_bytes() {
        if *byte == b'\'' {
            result.extend(b"'\\''");
        } else {
            result.push(*byte);
        }
    }
    result.push(b'\'');
    OsString::from_vec(result)
}

/// A line for a script. The command reads each word unchanged, whatever is in it. The command itself is code, so it has
/// to be fixed.
pub fn line(command: &'static str, words: &[&str]) -> String {
    let mut line = command.to_owned();
    for word in words {
        line.push(' ');
        line.push_str(&quote(word.as_ref()).to_string_lossy());
    }
    line.push('\n');
    line
}

#[cfg(test)]
mod integration {
    use super::*;
    use std::process::Command;

    #[test]
    fn words_of_a_script_are_no_code() {
        let words = ["", "it's", "$(id) `id` $HOME", "a; b\n#"];
        let script = line("printf '%s|'", &words) + &line("printf", &["%s", "end"]);
        let output = Command::new("sh").args(["-c", &script]).output().unwrap();
        let expected = words.join("|") + "|end";
        assert_eq!(String::from_utf8(output.stdout).unwrap(), expected);
    }
}

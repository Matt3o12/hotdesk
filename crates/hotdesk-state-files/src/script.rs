//! What the start of a file says about the program that runs it.

use std::{
    fs::OpenOptions,
    io::Read,
    os::unix::fs::OpenOptionsExt,
    path::{Path, PathBuf},
};

use rustix::fs::OFlags;

/// Longer first lines are cut off by Linux as well.
const MAX_START: u64 = 256;

/// The first four bytes of programs for macOS.
const MACH_O: &[&[u8]] = &[
    b"\xca\xfe\xba\xbe",
    b"\xca\xfe\xba\xbf",
    b"\xce\xfa\xed\xfe",
    b"\xcf\xfa\xed\xfe",
    b"\xfe\xed\xfa\xce",
    b"\xfe\xed\xfa\xcf",
];

#[derive(Debug, PartialEq, Eq)]
pub enum Interpreter {
    /// It is no script, or one that the shell runs itself.
    None,
    /// A program for macOS
    MacOs,
    Path(PathBuf),
    /// `env` looks for it in `PATH`.
    Name(String),
    Unknown,
}

/// The start of a regular file. Returns nothing if there is none, or if it cannot be read.
pub fn start(path: &Path) -> Option<Vec<u8>> {
    // Without waiting for the other side of a named pipe
    let flags = OFlags::NOFOLLOW | OFlags::NONBLOCK;
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(flags.bits().cast_signed())
        .open(path)
        .ok()?;
    if !file.metadata().ok()?.is_file() {
        return None;
    }
    let mut start = Vec::new();
    file.take(MAX_START).read_to_end(&mut start).ok()?;
    Some(start)
}

pub fn interpreter(start: &[u8]) -> Interpreter {
    if MACH_O.iter().any(|magic| start.starts_with(magic)) {
        return Interpreter::MacOs;
    }
    let Some(line) = start.strip_prefix(b"#!") else {
        return Interpreter::None;
    };
    let line = line.split(|byte| *byte == b'\n').next().unwrap_or_default();
    let Ok(line) = std::str::from_utf8(line) else {
        return Interpreter::Unknown;
    };
    let line = line.trim();
    let (program, argument) = line.split_once([' ', '\t']).unwrap_or((line, ""));
    let program = Path::new(program);
    if program.file_name().is_none_or(|name| name != "env") {
        return if program.is_absolute() {
            Interpreter::Path(program.to_owned())
        } else {
            Interpreter::Unknown
        };
    }
    let argument = argument.trim();
    let name = if let Some(words) = argument.strip_prefix("-S") {
        // Variables may come first.
        words.split_whitespace().find(|word| !word.contains('='))
    } else {
        // Linux passes on everything as one word, so `env python3 -u` fails there.
        Some(argument)
    };
    match name {
        None | Some("") => Interpreter::Unknown,
        Some(name) if name.starts_with('-') => Interpreter::Unknown,
        Some(name) if name.starts_with('/') => Interpreter::Path(name.into()),
        Some(name) => Interpreter::Name(name.to_owned()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, os::unix::fs::symlink};

    #[test]
    fn the_first_line_names_the_interpreter() {
        let path = |path: &str| Interpreter::Path(path.into());
        let name = |name: &str| Interpreter::Name(name.to_owned());
        for (start, expected) in [
            ("#!/bin/sh\necho", path("/bin/sh")),
            ("#! /bin/bash -e", path("/bin/bash")),
            ("#!/usr/bin/env python3\n", name("python3")),
            ("#!/usr/bin/env python3 -u\n", name("python3 -u")),
            ("#!/usr/bin/env -S A=1 python3 -u\n", name("python3")),
            ("#!/usr/bin/env -S /a/b\n", path("/a/b")),
            ("#!/usr/bin/env -i python3\n", Interpreter::Unknown),
            ("#!/usr/bin/env\n", Interpreter::Unknown),
            ("#!relative\n", Interpreter::Unknown),
            ("#!\n", Interpreter::Unknown),
            ("echo", Interpreter::None),
            ("\x7fELF", Interpreter::None),
            ("", Interpreter::None),
        ] {
            assert_eq!(interpreter(start.as_bytes()), expected, "{start}");
        }
        assert_eq!(
            interpreter(b"\xcf\xfa\xed\xfe\x0c\0\0\x01"),
            Interpreter::MacOs
        );
    }

    #[test]
    fn only_the_start_of_regular_files_is_read() {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("file");
        fs::write(&file, [b'x'; 1000]).unwrap();
        assert_eq!(start(&file).unwrap().len(), 256);
        let link = folder.path().join("link");
        symlink(&file, &link).unwrap();
        assert_eq!(start(&link), None);
        assert_eq!(start(folder.path()), None);
        assert_eq!(start(&folder.path().join("missing")), None);
    }
}

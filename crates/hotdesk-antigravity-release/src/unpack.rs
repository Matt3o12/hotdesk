//! Finds the program in an archive. Nothing in it decides where anything is written.

use std::io::Read;

use anyhow::{Context, Result, bail, ensure};
use flate2::read::GzDecoder;
use tar::Archive;

/// The only file in the archive
const NAME: &[u8] = b"antigravity";

/// No program is that large. Little can be unpacked to very much.
const MAX_SIZE: u64 = 4 << 30;

/// For what the format adds to the file
const SPARE: u64 = 1 << 20;

/// Calls `write` with the length and the content of the program. Fails if there is anything else in the archive, which is
/// only certain after that.
pub fn program(
    packed: impl Read,
    write: impl FnOnce(u64, &mut dyn Read) -> Result<()>,
) -> Result<()> {
    let unpacked = GzDecoder::new(packed).take(MAX_SIZE + SPARE);
    let mut archive = Archive::new(unpacked);
    // Without this, special entries could change the name or the size of the next one, and have any length themselves.
    let mut entries = archive.entries()?.raw(true);
    let mut entry = entries
        .next()
        .context("the archive is empty")?
        .context("cannot read the archive")?;
    ensure!(
        entry.header().entry_type().is_file() && *entry.path_bytes() == *NAME,
        "the archive contains something other than the program"
    );
    let size = entry.size();
    ensure!(
        (1..=MAX_SIZE).contains(&size),
        "the program in the archive has an impossible size"
    );
    write(size, &mut entry)?;
    drop(entry);
    match entries.next() {
        None => Ok(()),
        Some(Ok(_)) => bail!("the archive contains more than the program"),
        Some(Err(error)) => Err(error).context("the archive is damaged"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use flate2::{Compression, write::GzEncoder};
    use std::io::{self, Write};
    use tar::{Builder, EntryType, Header};

    type Entry<'a> = (EntryType, &'a str, u64, &'a [u8]);

    const PROGRAM: Entry = (EntryType::Regular, "antigravity", 7, b"program");

    /// An archive with these entries, whatever they claim
    fn pack(entries: &[Entry]) -> Vec<u8> {
        let mut builder = Builder::new(GzEncoder::new(Vec::new(), Compression::fast()));
        for (kind, name, size, content) in entries {
            let mut header = Header::new_gnu();
            // The library refuses names that lead somewhere else.
            header.as_old_mut().name[..name.len()].copy_from_slice(name.as_bytes());
            header.set_entry_type(*kind);
            if kind.is_symlink() || kind.is_hard_link() {
                header.set_link_name("/etc/passwd").unwrap();
            }
            header.set_size(*size);
            header.set_cksum();
            builder.append(&header, *content).unwrap();
        }
        builder.into_inner().unwrap().finish().unwrap()
    }

    /// The content of the program, if everything was right
    fn unpack(packed: &[u8]) -> Result<Vec<u8>> {
        let mut found = Vec::new();
        program(packed, |size, content| {
            let length = content.read_to_end(&mut found)?;
            ensure!(length as u64 == size, "too short");
            Ok(())
        })?;
        Ok(found)
    }

    #[test]
    fn the_program_is_found() {
        assert_eq!(unpack(&pack(&[PROGRAM])).unwrap(), b"program");
    }

    #[test]
    fn anything_else_is_refused() {
        let link = |kind, name| (kind, name, 0, &b""[..]);
        for entries in [
            &[] as &[Entry],
            &[link(EntryType::Symlink, "antigravity")],
            &[link(EntryType::Link, "antigravity")],
            &[link(EntryType::Directory, "antigravity")],
            &[link(EntryType::Regular, "antigravity")],
            &[(EntryType::Regular, "../antigravity", 7, b"program")],
            &[(EntryType::Regular, "/antigravity", 7, b"program")],
            &[(EntryType::Regular, "other", 7, b"program")],
            // The next entry would get this name.
            &[(EntryType::GNULongName, "a", 11, b"antigravity"), PROGRAM],
            &[PROGRAM, PROGRAM],
            &[PROGRAM, link(EntryType::Symlink, "other")],
            &[link(EntryType::Symlink, "other"), PROGRAM],
            // Shorter than it claims
            &[(EntryType::Regular, "antigravity", 7000, b"program")],
            &[(EntryType::Regular, "antigravity", u64::MAX / 2, b"program")],
        ] {
            assert!(unpack(&pack(entries)).is_err(), "{entries:?}");
        }
        let packed = pack(&[PROGRAM]);
        assert!(unpack(&packed[..packed.len() / 2]).is_err());
        assert!(unpack(b"no archive").is_err());
    }

    #[test]
    fn an_impossible_size_is_not_even_started() {
        let packed = pack(&[(EntryType::Regular, "antigravity", MAX_SIZE + 1, b"")]);
        let result = program(&packed[..], |_, _| panic!("it was started"));
        assert!(result.unwrap_err().to_string().contains("impossible size"));
    }

    /// What follows the program can be huge as well.
    #[test]
    fn nobody_unpacks_without_end() {
        let mut packed = GzEncoder::new(Vec::new(), Compression::fast());
        packed.write_all(&[0; 512]).unwrap();
        // No headers, which would end the search for another entry.
        io::copy(&mut io::repeat(1).take(1 << 20), &mut packed).unwrap();
        assert!(unpack(&packed.finish().unwrap()).is_err());
    }
}

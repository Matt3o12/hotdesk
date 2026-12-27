use std::{
    fs::OpenOptions,
    io::{ErrorKind, Read},
    os::unix::fs::OpenOptionsExt,
    path::Path,
};

use anyhow::{Context, Result};
use rustix::fs::OFlags;

/// What is at a path in the state
pub enum Content {
    Missing,
    File(Vec<u8>),
    Link,
    TooLarge,
}

/// Reads a file, but does not follow a link. An agent could have created it.
pub fn read(path: &Path, limit: u64) -> Result<Content> {
    // Without waiting for the other side of a named pipe
    let flags = OFlags::NOFOLLOW | OFlags::NONBLOCK;
    let opened = OpenOptions::new()
        .read(true)
        .custom_flags(flags.bits().cast_signed())
        .open(path);
    let file = match opened {
        Ok(file) => file,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(Content::Missing),
        Err(_) if path.is_symlink() => return Ok(Content::Link),
        Err(error) => return Err(error).with_context(|| format!("cannot read {}", path.display())),
    };
    let metadata = file.metadata()?;
    if !metadata.is_file() {
        // The agent cannot read it either.
        return Ok(Content::Missing);
    }
    if metadata.len() > limit {
        return Ok(Content::TooLarge);
    }
    let mut content = Vec::new();
    file.take(limit)
        .read_to_end(&mut content)
        .with_context(|| format!("cannot read {}", path.display()))?;
    Ok(Content::File(content))
}

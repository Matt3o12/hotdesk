//! What the editor in the VM and hotdesk on the host say to each other.
//!
//! Each file has a connection of its own:
//!
//! 1. The VM sends a [`Request`].
//! 2. The host sends an [`Answer`]. With [`Answer::Send`], the VM sends the content, and the host answers again once the
//!    user has closed the editor.
//! 3. After [`Answer::Changed`], the VM writes the file and sends [`WRITTEN`].
//!
//! The host must not trust anything of this.

use std::{
    ffi::OsString,
    io::{Error, ErrorKind, Read, Result, Write},
    os::unix::ffi::{OsStrExt, OsStringExt},
    path::PathBuf,
};

/// The variable with the socket for the terminal of a program
pub const SOCKET: &str = "HOTDESK_EDITOR_SOCKET";

/// Larger files are for the editor in the VM.
pub const MAX_SIZE: u64 = 100_000_000;

/// What the VM sends when it has written the file
pub const WRITTEN: u8 = b'W';

/// Linux allows no longer ones.
const MAX_PATH: usize = 4096;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Request {
    /// Absolute. The host only shows it and never opens it.
    pub path: PathBuf,
    /// None if there is no such file yet
    pub size: Option<u64>,
}

impl Request {
    pub fn write(&self, mut to: impl Write) -> Result<()> {
        let path = self.path.as_os_str().as_bytes();
        let length = u16::try_from(path.len()).map_err(|_| invalid())?;
        let mut bytes = length.to_be_bytes().to_vec();
        bytes.extend(path);
        // No file can have this size.
        bytes.extend(self.size.unwrap_or(u64::MAX).to_be_bytes());
        to.write_all(&bytes)
    }

    pub fn read(mut from: impl Read) -> Result<Self> {
        let mut length = [0; 2];
        from.read_exact(&mut length)?;
        let length = usize::from(u16::from_be_bytes(length));
        if length > MAX_PATH {
            return Err(invalid());
        }
        let mut path = vec![0; length];
        from.read_exact(&mut path)?;
        let path = PathBuf::from(OsString::from_vec(path));
        let size = Some(read_size(from)?).filter(|size| *size != u64::MAX);
        if !path.is_absolute() || size.is_some_and(|size| size > MAX_SIZE) {
            return Err(invalid());
        }
        Ok(Self { path, size })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Answer {
    /// The host wants the content.
    Send,
    /// The terminal cannot show dialogs.
    UseVi,
    /// Another file is open in this terminal.
    Busy,
    Declined,
    /// The user has not answered.
    Expired,
    /// The editor said so, or the user has stopped it.
    Failed,
    /// There is no such command on the host.
    NoEditor,
    Unchanged,
    /// The new content
    Changed(Vec<u8>),
}

impl Answer {
    pub fn write(&self, mut to: impl Write) -> Result<()> {
        let letter = match self {
            Self::Send => b'S',
            Self::UseVi => b'V',
            Self::Busy => b'B',
            Self::Declined => b'D',
            Self::Expired => b'E',
            Self::Failed => b'F',
            Self::NoEditor => b'N',
            Self::Unchanged => b'U',
            Self::Changed(_) => b'C',
        };
        to.write_all(&[letter])?;
        if let Self::Changed(content) = self {
            to.write_all(&(content.len() as u64).to_be_bytes())?;
            to.write_all(content)?;
        }
        Ok(())
    }

    pub fn read(mut from: impl Read) -> Result<Self> {
        let mut letter = [0];
        from.read_exact(&mut letter)?;
        Ok(match letter {
            [b'S'] => Self::Send,
            [b'V'] => Self::UseVi,
            [b'B'] => Self::Busy,
            [b'D'] => Self::Declined,
            [b'E'] => Self::Expired,
            [b'F'] => Self::Failed,
            [b'N'] => Self::NoEditor,
            [b'U'] => Self::Unchanged,
            [b'C'] => {
                let size = read_size(&mut from)?;
                Self::Changed(read_content(from, size)?)
            }
            _ => return Err(invalid()),
        })
    }
}

/// Reads exactly this much, and only needs memory for what really arrives.
pub fn read_content(from: impl Read, size: u64) -> Result<Vec<u8>> {
    let mut content = Vec::new();
    from.take(size).read_to_end(&mut content)?;
    if content.len() as u64 == size {
        Ok(content)
    } else {
        Err(ErrorKind::UnexpectedEof.into())
    }
}

fn read_size(mut from: impl Read) -> Result<u64> {
    let mut size = [0; 8];
    from.read_exact(&mut size)?;
    Ok(u64::from_be_bytes(size))
}

fn invalid() -> Error {
    ErrorKind::InvalidData.into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn both_sides_understand_each_other() {
        for size in [None, Some(0), Some(MAX_SIZE)] {
            let path = PathBuf::from(OsString::from_vec(b"/a/\xff\n".to_vec()));
            let request = Request { path, size };
            let mut bytes = Vec::new();
            request.write(&mut bytes).unwrap();
            assert_eq!(Request::read(&bytes[..]).unwrap(), request);
        }
        for answer in [
            Answer::Send,
            Answer::UseVi,
            Answer::Busy,
            Answer::Declined,
            Answer::Expired,
            Answer::Failed,
            Answer::NoEditor,
            Answer::Unchanged,
            Answer::Changed(b"text".to_vec()),
        ] {
            let mut bytes = Vec::new();
            answer.write(&mut bytes).unwrap();
            assert_eq!(Answer::read(&bytes[..]).unwrap(), answer);
        }
    }

    #[test]
    fn the_host_accepts_nothing_else() {
        let request = |path: &str, size: u64| {
            let mut bytes = u16::try_from(path.len()).unwrap().to_be_bytes().to_vec();
            bytes.extend(path.as_bytes());
            bytes.extend(size.to_be_bytes());
            bytes
        };
        assert!(Request::read(&request("/a", 1)[..]).is_ok());
        let long = format!("/{}", "a".repeat(MAX_PATH));
        for bytes in [
            request("a", 1),
            request("", 1),
            request(&long, 1),
            request("/a", MAX_SIZE + 1),
            request("/a", 1)[..5].to_vec(),
        ] {
            assert!(Request::read(&bytes[..]).is_err());
        }
        // The VM can promise more than it sends.
        assert!(read_content(&b"text"[..], MAX_SIZE).is_err());
        assert_eq!(read_content(&b"text"[..], 2).unwrap(), b"te");
    }
}

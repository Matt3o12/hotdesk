//! Each chunk starts with its length, a big-endian number of four bytes. An empty one is the end. The
//! largest number says that the connection is broken. This can also follow after the end, if the other
//! side is still sending.

use std::{
    io::{self, BufRead, BufReader, ErrorKind, IoSlice, Read, Write},
    os::unix::net::UnixStream,
};

use hotdesk_wake::Wakeable;

const END: u32 = 0;
const BROKEN: u32 = u32::MAX;

/// A packet of vsock has at most 64 KB.
const PACKET: usize = 64 << 10;

/// The most data that fits into a packet together with its length. With more, each chunk would need a
/// second packet for a few bytes.
pub const MAX_DATA: usize = PACKET - 4;

/// Puts everything into chunks. Each write is sent at once.
pub struct Writer<W>(W);

impl<W: Write> Writer<W> {
    pub fn new(output: W) -> Self {
        Self(output)
    }

    /// Says that all of the data was sent.
    pub fn end(&mut self) -> io::Result<()> {
        self.0.write_all(&END.to_be_bytes())
    }

    /// Says that the connection is broken, so that something may be missing in both directions.
    pub fn break_off(&mut self) -> io::Result<()> {
        self.0.write_all(&BROKEN.to_be_bytes())
    }
}

impl<W: Write> Write for Writer<W> {
    /// Fails if it cannot write all of the chunk, because nothing could follow then.
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        let data = data.get(..MAX_DATA).unwrap_or(data);
        // An empty chunk would be the end.
        if data.is_empty() {
            return Ok(0);
        }
        let header = u32::try_from(data.len())
            .map_err(io::Error::other)?
            .to_be_bytes();
        // Usually, a single call is enough for both.
        let written = loop {
            match self
                .0
                .write_vectored(&[IoSlice::new(&header), IoSlice::new(data)])
            {
                Err(error) if error.kind() == ErrorKind::Interrupted => {}
                result => break result?,
            }
        };
        let rest = header.get(written..).unwrap_or_default();
        self.0.write_all(rest)?;
        let written = written.saturating_sub(header.len());
        self.0.write_all(data.get(written..).unwrap_or_default())?;
        Ok(data.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        self.0.flush()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum State {
    Open,
    Ended,
    Broken,
}

/// Reads what is in the chunks. Can go on after any error that is temporary.
///
/// Only the real end looks like one. A connection that is broken or closed without it is an error.
pub struct Reader<R> {
    input: BufReader<R>,
    header: [u8; 4],
    /// How much of the header is there.
    header_length: usize,
    /// What is missing of the current chunk.
    rest: usize,
    state: State,
}

impl<'a> Reader<Wakeable<'a>> {
    /// For [`pass_on`](crate::pass_on), where another thread may shut the tunnel down in the meantime.
    pub fn of(tunnel: &'a UnixStream) -> Self {
        Self::new(Wakeable(tunnel))
    }
}

impl<R: Read> Reader<R> {
    pub fn new(input: R) -> Self {
        Self {
            input: BufReader::with_capacity(PACKET, input),
            header: [0; 4],
            header_length: 0,
            rest: 0,
            state: State::Open,
        }
    }

    /// Whether the other side has said so.
    pub(crate) fn is_broken(&self) -> bool {
        self.state == State::Broken
    }

    /// Waits after the end until the other side closes the connection. Fails if it says before that the
    /// connection is broken. Then it can be called again.
    pub(crate) fn wait_until_closed(&mut self) -> io::Result<()> {
        loop {
            if self.is_broken() {
                let length = self.input.fill_buf()?.len();
                if length == 0 {
                    return Ok(());
                }
                self.input.consume(length);
            } else {
                match self.read_header()? {
                    None => return Ok(()),
                    Some(BROKEN) => {
                        self.state = State::Broken;
                        return Err(ErrorKind::ConnectionReset.into());
                    }
                    Some(_) => return Err(ErrorKind::InvalidData.into()),
                }
            }
        }
    }

    /// Nothing if the connection was closed before it.
    fn read_header(&mut self) -> io::Result<Option<u32>> {
        while let Some(missing) = self.header.get_mut(self.header_length..)
            && !missing.is_empty()
        {
            let length = self.input.read(missing)?;
            if length == 0 {
                return if self.header_length == 0 {
                    Ok(None)
                } else {
                    Err(ErrorKind::UnexpectedEof.into())
                };
            }
            self.header_length += length;
        }
        self.header_length = 0;
        Ok(Some(u32::from_be_bytes(self.header)))
    }
}

impl<R: Read> BufRead for Reader<R> {
    fn fill_buf(&mut self) -> io::Result<&[u8]> {
        while self.rest == 0 {
            match self.state {
                State::Open => {}
                State::Ended => return Ok(&[]),
                State::Broken => return Err(ErrorKind::ConnectionReset.into()),
            }
            match self.read_header()? {
                None => return Err(ErrorKind::UnexpectedEof.into()),
                Some(END) => self.state = State::Ended,
                Some(BROKEN) => self.state = State::Broken,
                Some(length) => self.rest = length as usize,
            }
        }
        let data = self.input.fill_buf()?;
        if data.is_empty() {
            return Err(ErrorKind::UnexpectedEof.into());
        }
        Ok(data.get(..self.rest).unwrap_or(data))
    }

    fn consume(&mut self, length: usize) {
        self.rest = self.rest.saturating_sub(length);
        self.input.consume(length);
    }
}

impl<R: Read> Read for Reader<R> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let length = self.fill_buf()?.read(buffer)?;
        self.consume(length);
        Ok(length)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Gives single bytes, and an error before each.
    struct Slow<'a>(&'a [u8], bool);

    impl Read for Slow<'_> {
        fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
            self.1 = !self.1;
            if self.1 {
                return Err(ErrorKind::WouldBlock.into());
            }
            let length = buffer.len().min(1);
            self.0.read(&mut buffer[..length])
        }
    }

    /// Repeats it until the result is not temporary.
    fn insist<T>(mut action: impl FnMut() -> io::Result<T>) -> io::Result<T> {
        loop {
            match action() {
                Err(error) if error.kind() == ErrorKind::WouldBlock => {}
                result => return result,
            }
        }
    }

    /// The data, and how it ends.
    fn read_all(chunks: &mut Reader<Slow>) -> (Vec<u8>, Result<(), ErrorKind>) {
        let mut data = Vec::new();
        let mut buffer = [0; 10];
        loop {
            match insist(|| chunks.read(&mut buffer)) {
                Ok(0) => return (data, Ok(())),
                Ok(length) => data.extend(&buffer[..length]),
                Err(error) => return (data, Err(error.kind())),
            }
        }
    }

    #[test]
    fn the_data_is_put_together() {
        let mut chunks = Reader::new(Slow(b"\0\0\0\x02ab\0\0\0\x01c\0\0\0\0", false));
        for data in [&b"abc"[..], b""] {
            assert_eq!(read_all(&mut chunks), (data.to_vec(), Ok(())));
        }
        insist(|| chunks.wait_until_closed()).unwrap();
    }

    #[test]
    fn only_the_real_end_is_one() {
        for (input, data, error) in [
            (&b""[..], &b""[..], ErrorKind::UnexpectedEof),
            (b"\0\0", b"", ErrorKind::UnexpectedEof),
            (b"\0\0\0\x02a", b"a", ErrorKind::UnexpectedEof),
            (b"\0\0\0\x02ab", b"ab", ErrorKind::UnexpectedEof),
            (b"\xff\xff\xff\xfeab", b"ab", ErrorKind::UnexpectedEof),
            (
                b"\0\0\0\x02ab\xff\xff\xff\xffmore",
                b"ab",
                ErrorKind::ConnectionReset,
            ),
        ] {
            let mut chunks = Reader::new(Slow(input, false));
            assert_eq!(read_all(&mut chunks), (data.to_vec(), Err(error)));
        }
    }

    #[test]
    fn a_connection_can_break_after_the_end() {
        for (input, error) in [
            (&b"\0\0\0\0\xff\xff\xff\xff"[..], ErrorKind::ConnectionReset),
            (b"\0\0\0\0\0\0\0\x01a", ErrorKind::InvalidData),
            (b"\0\0\0\0\xff\xff", ErrorKind::UnexpectedEof),
        ] {
            let mut chunks = Reader::new(Slow(input, false));
            assert_eq!(read_all(&mut chunks), (Vec::new(), Ok(())));
            let result = insist(|| chunks.wait_until_closed());
            assert_eq!(result.unwrap_err().kind(), error);
            if chunks.is_broken() {
                insist(|| chunks.wait_until_closed()).unwrap();
            }
        }
    }

    /// Takes a few bytes at a time, after an interruption.
    struct Narrow(Vec<u8>, bool);

    impl Write for Narrow {
        fn write(&mut self, data: &[u8]) -> io::Result<usize> {
            self.1 = !self.1;
            if self.1 {
                return Err(ErrorKind::Interrupted.into());
            }
            let length = data.len().min(3);
            self.0.extend(&data[..length]);
            Ok(length)
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn what_is_written_can_be_read() {
        let data: Vec<u8> = (0..=255).cycle().take(200_000).collect();
        for parts in [7, 1000, 200_000] {
            let mut wide = Writer::new(Vec::new());
            let mut narrow = Writer::new(Narrow(Vec::new(), false));
            for part in data.chunks(parts) {
                wide.write_all(part).unwrap();
                // Not the end
                assert_eq!(wide.write(b"").unwrap(), 0);
                narrow.write_all(part).unwrap();
            }
            wide.end().unwrap();
            narrow.end().unwrap();
            assert!(wide.0.iter().eq(&narrow.0.0));
            let (read, end) = read_all(&mut Reader::new(Slow(&wide.0, false)));
            assert!(read.iter().eq(&data));
            assert_eq!(end, Ok(()));
        }
    }
}

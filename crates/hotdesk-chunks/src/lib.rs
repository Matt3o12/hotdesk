//! How the VM sends data.
//!
//! macOS forgets that a VM has finished sending while some of its data is still on the way, and only
//! notices when the VM closes the whole connection. So the VM says it in the data itself: everything
//! comes in chunks. Each starts with its length, a big-endian number of four bytes. An empty one is the
//! end. In the other direction, there is only the data, because its end always arrives.

use std::io::{self, ErrorKind, IoSlice, Read, Write};

/// Puts everything into chunks.
pub struct Writer<W>(W);

impl<W: Write> Writer<W> {
    pub fn new(output: W) -> Self {
        Self(output)
    }

    /// Tells the other side that nothing follows.
    pub fn finish(mut self) -> io::Result<()> {
        self.0.write_all(&[0; 4])
    }
}

impl<W: Write> Write for Writer<W> {
    /// Fails if it cannot write all of the chunk, because nothing could follow then.
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        // An empty chunk would be the end.
        if data.is_empty() {
            return Ok(0);
        }
        let length = u32::try_from(data.len()).unwrap_or(u32::MAX);
        let data = data.get(..length as usize).unwrap_or(data);
        let header = length.to_be_bytes();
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

/// Reads what is in the chunks. Can go on after any error that is temporary.
pub struct Reader<R> {
    input: R,
    header: [u8; 4],
    /// How much of the header is there.
    header_length: usize,
    /// What is missing of the current chunk.
    rest: usize,
    has_ended: bool,
}

impl<R> Reader<R> {
    pub fn new(input: R) -> Self {
        Self {
            input,
            header: [0; 4],
            header_length: 0,
            rest: 0,
            has_ended: false,
        }
    }
}

impl<R: Read> Read for Reader<R> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        while self.rest == 0 && !self.has_ended {
            let missing = self.header.get_mut(self.header_length..);
            let length = self.input.read(missing.unwrap_or_default())?;
            self.header_length += length;
            if self.header_length == self.header.len() {
                self.header_length = 0;
                self.rest = u32::from_be_bytes(self.header) as usize;
                self.has_ended = self.rest == 0;
            }
            // The VM has closed the connection.
            self.has_ended |= length == 0;
        }
        let wanted = self.rest.min(buffer.len());
        if wanted == 0 {
            return Ok(0);
        }
        let length = self
            .input
            .read(buffer.get_mut(..wanted).unwrap_or_default())?;
        self.rest -= length;
        if length == 0 {
            self.rest = 0;
            self.has_ended = true;
        }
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

    fn read_all(input: &[u8]) -> Vec<u8> {
        let mut chunks = Reader::new(Slow(input, false));
        let mut data = Vec::new();
        let mut buffer = [0; 10];
        loop {
            match chunks.read(&mut buffer) {
                Ok(0) => break,
                Ok(length) => data.extend(&buffer[..length]),
                Err(error) => assert_eq!(error.kind(), ErrorKind::WouldBlock),
            }
        }
        // It stays at the end.
        assert_eq!(chunks.read(&mut buffer).unwrap(), 0);
        data
    }

    #[test]
    fn the_data_is_put_together() {
        assert_eq!(read_all(b"\0\0\0\x02ab\0\0\0\x01c\0\0\0\0more"), b"abc");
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
        let data: Vec<u8> = (0..=255).cycle().take(1000).collect();
        let mut wide = Vec::new();
        let mut narrow = Narrow(Vec::new(), false);
        for parts in [1, 7, 1000] {
            wide.clear();
            narrow.0.clear();
            let mut writers = (Writer::new(&mut wide), Writer::new(&mut narrow));
            for part in data.chunks(parts) {
                writers.0.write_all(part).unwrap();
                // Not the end
                assert_eq!(writers.0.write(b"").unwrap(), 0);
                writers.1.write_all(part).unwrap();
            }
            writers.0.finish().unwrap();
            writers.1.finish().unwrap();
            assert_eq!(wide, narrow.0);
            wide.extend(b"more");
            assert_eq!(read_all(&wide), data);
        }
    }

    #[test]
    fn a_closed_connection_is_an_end_too() {
        for (input, data) in [
            (&b""[..], &b""[..]),
            (b"\0\0", b""),
            (b"\0\0\0\x02ab", b"ab"),
            (b"\xff\xff\xff\xffab", b"ab"),
        ] {
            assert_eq!(read_all(input), data);
        }
    }
}

//! What a client asks for, and the answers.

use std::{
    io::{self, BufRead, Error, ErrorKind, Read, Write},
    net::{Ipv4Addr, Ipv6Addr},
};

/// For everything before the connection. Servers usually allow about as much.
const MAX_HEADER: u64 = 16 << 10;

const SOCKS5: u8 = 5;

// Results in SOCKS5
const FAILED: u8 = 1;
const NETWORK_UNREACHABLE: u8 = 3;
const HOST_UNREACHABLE: u8 = 4;
const REFUSED: u8 = 5;
const TIMED_OUT: u8 = 6;
const UNKNOWN_COMMAND: u8 = 7;
const UNKNOWN_ADDRESS: u8 = 8;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Protocol {
    Http,
    Socks5,
}

/// Where the client wants to connect to.
#[derive(Debug, PartialEq, Eq)]
pub struct Request {
    protocol: Protocol,
    /// A name or an address.
    pub host: String,
    pub port: u16,
}

/// Reads no more than the request itself, except into the buffer. If it cannot be understood, the
/// client gets an answer and this fails.
pub fn read(input: &mut impl BufRead, output: &mut impl Write) -> io::Result<Request> {
    match input.fill_buf()?.first() {
        None => Err(ErrorKind::UnexpectedEof.into()),
        Some(&SOCKS5) => read_socks(input, output),
        Some(_) => read_http(input, output),
    }
}

fn read_http(input: &mut impl BufRead, output: &mut impl Write) -> io::Result<Request> {
    let mut input = input.take(MAX_HEADER);
    let mut first = Vec::new();
    input.read_until(b'\n', &mut first)?;
    // Nothing in the other lines matters.
    let mut line = Vec::new();
    loop {
        line.clear();
        input.read_until(b'\n', &mut line)?;
        if !line.ends_with(b"\n") {
            refuse_http(
                output,
                "400 Bad Request",
                "The request is incomplete or too long",
            )?;
            return Err(ErrorKind::InvalidData.into());
        }
        if line.trim_ascii().is_empty() {
            break;
        }
    }

    let first = String::from_utf8_lossy(&first);
    let mut words = first.split_ascii_whitespace();
    if words.next() != Some("CONNECT") {
        let reason = "This proxy only supports CONNECT. Without a proxy, HTTP works in this VM too";
        refuse_http(output, "405 Method Not Allowed", reason)?;
        return Err(ErrorKind::Unsupported.into());
    }
    let Some((host, port)) = words.next().and_then(split_address) else {
        refuse_http(output, "400 Bad Request", "CONNECT needs a host and a port")?;
        return Err(ErrorKind::InvalidData.into());
    };
    Ok(Request {
        protocol: Protocol::Http,
        host: host.to_owned(),
        port,
    })
}

/// `name:port`, `1.2.3.4:port` or `[::1]:port`
fn split_address(text: &str) -> Option<(&str, u16)> {
    let (host, port) = text.rsplit_once(':')?;
    let host = match host.strip_prefix('[') {
        Some(host) => host.strip_suffix(']')?,
        None if host.contains(':') => return None,
        None => host,
    };
    (!host.is_empty()).then_some((host, port.parse().ok()?))
}

fn refuse_http(output: &mut impl Write, status: &str, reason: &str) -> io::Result<()> {
    // In one piece, because some programs only read once.
    let answer = format!(
        "HTTP/1.1 {status}\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Length: {}\r\n\
         Connection: close\r\n\r\n{reason}\n",
        reason.len() + 1
    );
    output.write_all(answer.as_bytes())
}

/// RFC 1928
fn read_socks(input: &mut impl BufRead, output: &mut impl Write) -> io::Result<Request> {
    let [_, count] = read_bytes(input)?;
    let mut methods = vec![0; count.into()];
    input.read_exact(&mut methods)?;
    // Without a login. Only this VM can open the socket.
    if !methods.contains(&0) {
        output.write_all(&[SOCKS5, 0xff])?;
        return Err(ErrorKind::Unsupported.into());
    }
    output.write_all(&[SOCKS5, 0])?;

    let [_, command, _, kind] = read_bytes(input)?;
    let host = match kind {
        1 => Ipv4Addr::from(read_bytes::<4>(input)?).to_string(),
        3 => {
            let [length] = read_bytes(input)?;
            let mut name = vec![0; length.into()];
            input.read_exact(&mut name)?;
            // A name that is no text cannot be found either.
            String::from_utf8_lossy(&name).into_owned()
        }
        4 => Ipv6Addr::from(read_bytes::<16>(input)?).to_string(),
        _ => {
            answer_socks(output, UNKNOWN_ADDRESS)?;
            return Err(ErrorKind::Unsupported.into());
        }
    };
    let port = u16::from_be_bytes(read_bytes(input)?);
    // The others are for UDP and for waiting for a connection.
    if command != 1 {
        answer_socks(output, UNKNOWN_COMMAND)?;
        return Err(ErrorKind::Unsupported.into());
    }
    Ok(Request {
        protocol: Protocol::Socks5,
        host,
        port,
    })
}

fn read_bytes<const N: usize>(input: &mut impl Read) -> io::Result<[u8; N]> {
    let mut bytes = [0; N];
    input.read_exact(&mut bytes)?;
    Ok(bytes)
}

/// The address in it is meant for commands that are not supported.
fn answer_socks(output: &mut impl Write, result: u8) -> io::Result<()> {
    output.write_all(&[SOCKS5, result, 0, 1, 0, 0, 0, 0, 0, 0])
}

impl Request {
    /// From here on, everything belongs to the connection.
    pub fn accept(&self, output: &mut impl Write) -> io::Result<()> {
        match self.protocol {
            Protocol::Http => output.write_all(b"HTTP/1.1 200 Connection established\r\n\r\n"),
            Protocol::Socks5 => answer_socks(output, 0),
        }
    }

    /// Tells the client why there is no connection.
    pub fn refuse(&self, output: &mut impl Write, error: &Error) -> io::Result<()> {
        match self.protocol {
            Protocol::Http => {
                let status = match error.kind() {
                    ErrorKind::TimedOut => "504 Gateway Timeout",
                    _ => "502 Bad Gateway",
                };
                let reason = format!(
                    "hotdesk cannot connect to {}, port {}: {error}",
                    self.host, self.port
                );
                // Most programs only show this line. The error is from the system, so it has no line
                // breaks.
                refuse_http(output, &format!("{status}: {error}"), &reason)
            }
            Protocol::Socks5 => answer_socks(
                output,
                match error.kind() {
                    ErrorKind::ConnectionRefused => REFUSED,
                    ErrorKind::HostUnreachable => HOST_UNREACHABLE,
                    ErrorKind::NetworkUnreachable => NETWORK_UNREACHABLE,
                    ErrorKind::TimedOut => TIMED_OUT,
                    _ => FAILED,
                },
            ),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(input: &[u8]) -> (io::Result<Request>, Vec<u8>) {
        let mut output = Vec::new();
        (read(&mut &*input, &mut output), output)
    }

    fn host_and_port(input: &[u8]) -> (String, u16) {
        let request = parse(input).0.unwrap();
        (request.host, request.port)
    }

    #[test]
    fn http() {
        let connect = |address: &str| {
            let header = "Host: x\r\nProxy-Authorization: Basic eA==\r\n";
            format!("CONNECT {address} HTTP/1.1\r\n{header}\r\n").into_bytes()
        };
        for (address, host, port) in [
            ("example.com:443", "example.com", 443),
            ("127.0.0.1:1", "127.0.0.1", 1),
            ("[2001:db8::1]:22", "2001:db8::1", 22),
        ] {
            assert_eq!(host_and_port(&connect(address)), (host.to_owned(), port));
        }
        for wrong in [
            "x", ":1", "x:", "x:65536", "x:-1", "::1:80", "[::1:80", "[]:1", "",
        ] {
            let (result, answer) = parse(&connect(wrong));
            assert!(result.is_err(), "{wrong}");
            assert!(answer.starts_with(b"HTTP/1.1 400 "), "{wrong}");
        }
    }

    #[test]
    fn the_rest_is_left_to_the_connection() {
        let mut input = &b"CONNECT a:1 HTTP/1.1\r\n\r\n\r\nrest"[..];
        read(&mut input, &mut Vec::new()).unwrap();
        assert_eq!(input, b"\r\nrest");
    }

    #[test]
    fn other_requests_are_refused() {
        let (result, answer) = parse(b"GET http://example.com/ HTTP/1.1\r\n\r\n");
        assert!(result.is_err());
        assert!(answer.starts_with(b"HTTP/1.1 405 "));
    }

    #[test]
    fn a_header_that_never_ends_is_refused() {
        for line in ["a", "a: b\r\n"] {
            let endless = format!("CONNECT a:1 HTTP/1.1\r\n{}", line.repeat(100_000));
            let mut input = endless.as_bytes();
            assert!(read(&mut input, &mut Vec::new()).is_err());
            let used = endless.len() - input.len();
            assert_eq!(used as u64, MAX_HEADER);
        }
    }

    #[test]
    fn socks() {
        let request = |kind: u8, address: &[u8]| {
            host_and_port(&[&[5, 2, 2, 0, 5, 1, 0, kind], address, &[1, 187]].concat())
        };
        assert_eq!(request(1, &[1, 2, 3, 4]), ("1.2.3.4".to_owned(), 443));
        assert_eq!(request(3, b"\x01a"), ("a".to_owned(), 443));
        let mut address = [0; 16];
        address[15] = 1;
        assert_eq!(request(4, &address), ("::1".to_owned(), 443));
    }

    #[test]
    fn what_socks_cannot_do_is_refused() {
        // Only with a password
        assert_eq!(parse(&[5, 1, 2]).1, [5, 0xff]);
        // UDP
        let (result, answer) = parse(&[5, 1, 0, 5, 3, 0, 1, 0, 0, 0, 0, 0, 0]);
        assert!(result.is_err());
        assert_eq!(answer.get(2..4), Some(&[5, UNKNOWN_COMMAND][..]));
        let (result, answer) = parse(&[5, 1, 0, 5, 1, 0, 9, 0, 0]);
        assert!(result.is_err());
        assert_eq!(answer.get(2..4), Some(&[5, UNKNOWN_ADDRESS][..]));
    }
}

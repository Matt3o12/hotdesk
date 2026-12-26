//! The head of an HTTP request, as far as it says which session is meant

use crate::DOMAIN;

/// What a new connection asks for
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Request {
    /// The session with this name, which has only lowercase letters, digits and hyphens
    Session(String),
    /// The names themselves
    Names,
    /// This computer, as `localhost` or with its address
    Local,
    /// A website under any other name, or without one. A website of somebody else can have led its own name to this
    /// computer, so it must not learn anything about sessions.
    Foreign,
    /// It mentions a name of hotdesk, but another program could understand it differently.
    Unclear,
    /// Anything else than HTTP/1
    Other,
}

/// Returns nothing if more has to arrive first.
pub fn parse(data: &[u8]) -> Option<Request> {
    let Some(end) = data.iter().position(|byte| *byte == b'\n') else {
        return (!can_become_http(data)).then_some(Request::Other);
    };
    let (first, rest) = data.split_at_checked(end + 1)?;
    let Some(target) = target(first) else {
        return Some(Request::Other);
    };
    let mut host = None;
    let mut is_clear = is_clean(first);
    for line in rest.split_inclusive(|byte| *byte == b'\n') {
        let text = line.strip_suffix(b"\n")?;
        let text = text.strip_suffix(b"\r").unwrap_or(text);
        if text.is_empty() {
            return Some(match host {
                _ if !is_clear => unclear(data),
                // With a whole URL, the client takes us for a proxy.
                Some(host) if target.is_none_or(|target| same(target, host)) => classify(host),
                Some(_) => unclear(data),
                None => target.map_or(Request::Foreign, |_| unclear(data)),
            });
        }
        let mut parts = text.splitn(2, |byte| *byte == b':');
        let name = parts.next().unwrap_or_default();
        // A line that starts with a space continues the last one, but not every program knows this.
        is_clear &= is_clean(line) && !name.is_empty() && name.iter().all(|byte| is_token(*byte));
        if name.trim_ascii().eq_ignore_ascii_case(b"host") {
            is_clear &= host.is_none();
            host = parts.next().map(<[u8]>::trim_ascii);
        }
    }
    None
}

/// Whether the first line is there, and belongs to HTTP
pub fn is_http(data: &[u8]) -> bool {
    let mut lines = data.split_inclusive(|byte| *byte == b'\n');
    let first = lines.next().unwrap_or_default();
    first.ends_with(b"\n") && target(first).is_some()
}

/// For a head that programs could understand in different ways. As long as it has nothing to do with names, the server
/// may decide about it.
pub fn unclear(head: &[u8]) -> Request {
    let domain = DOMAIN.as_bytes();
    let mut before = None;
    let mentions = head.windows(domain.len()).enumerate().any(|(at, part)| {
        // Projects can have names like `my-hotdesk.localhost`.
        let is_whole = !before.is_some_and(is_part_of_label);
        before = head.get(at).copied();
        is_whole && part.eq_ignore_ascii_case(domain)
    });
    if mentions {
        Request::Unclear
    } else {
        Request::Foreign
    }
}

/// The first line without its end, or the start of it
fn can_become_http(line: &[u8]) -> bool {
    let method = line.split(|byte| *byte == b' ').next().unwrap_or_default();
    is_method(method) || line.is_empty()
}

fn is_method(word: &[u8]) -> bool {
    (1..=30).contains(&word.len())
        && word
            .iter()
            .all(|byte| byte.is_ascii_uppercase() || b"-_".contains(byte))
}

/// Returns nothing if this is not the first line of a request in HTTP/1. Otherwise returns the host in it, if there is one.
#[allow(
    clippy::option_option,
    reason = "both are possible, and it is only used here"
)]
fn target(line: &[u8]) -> Option<Option<&[u8]>> {
    let mut words = line.trim_ascii_end().split(|byte| *byte == b' ');
    let (method, target, version) = (words.next()?, words.next()?, words.next()?);
    if words.next().is_some() || !is_method(method) || !version.starts_with(b"HTTP/1.") {
        return None;
    }
    let scheme = target.get(..7).unwrap_or_default();
    if !scheme.eq_ignore_ascii_case(b"http://") {
        return Some(None);
    }
    let rest = target.get(7..).unwrap_or_default();
    let host = rest.split(|byte| b"/?#".contains(byte)).next();
    Some(host)
}

/// A single `\r` ends a line for some programs, and `\0` a text.
fn is_clean(line: &[u8]) -> bool {
    let text = line.strip_suffix(b"\n").unwrap_or(line);
    let text = text.strip_suffix(b"\r").unwrap_or(text);
    !text.iter().any(|byte| b"\r\0".contains(byte))
}

fn is_token(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&byte)
}

fn same(one: &[u8], other: &[u8]) -> bool {
    one.eq_ignore_ascii_case(other)
}

fn classify(host: &[u8]) -> Request {
    let Ok(host) = str::from_utf8(host) else {
        return unclear(host);
    };
    // SSH can have changed the port on the way, so it says nothing.
    let name = match host.rsplit_once(':') {
        Some((name, port)) if port.bytes().all(|byte| byte.is_ascii_digit()) => name,
        _ => host,
    };
    let name = name.to_ascii_lowercase();
    let name = name.strip_suffix('.').unwrap_or(&name);
    if name == DOMAIN {
        return Request::Names;
    }
    if ["localhost", "127.0.0.1", "[::1]"].contains(&name) {
        return Request::Local;
    }
    let session = name.strip_suffix(DOMAIN).and_then(|n| n.strip_suffix('.'));
    match session {
        Some(name) if is_name(name) => Request::Session(name.to_owned()),
        // Everybody understands it in the same way, and it is not below ours.
        None if is_domain(name) => Request::Foreign,
        _ => unclear(host.as_bytes()),
    }
}

fn is_domain(name: &str) -> bool {
    let is_label = |label: &str| !label.is_empty() && label.bytes().all(is_part_of_label);
    name.split('.').all(is_label)
}

fn is_part_of_label(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || b"-_".contains(&byte)
}

fn is_name(text: &str) -> bool {
    let is_possible = |byte: u8| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-';
    (1..=63).contains(&text.len()) && text.bytes().all(is_possible)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn with_host(host: &str) -> Option<Request> {
        parse(
            format!("GET / HTTP/1.1\r\nAccept: */*\r\nHost: {host}\r\nX: y\r\n\r\nbody").as_bytes(),
        )
    }

    fn session(name: &str) -> Request {
        Request::Session(name.to_owned())
    }

    #[test]
    fn the_host_decides() {
        for (host, expected) in [
            ("a.hotdesk.localhost:3000", session("a")),
            ("fix-login-2.hotdesk.localhost", session("fix-login-2")),
            ("A.HotDesk.LocalHost:1", session("a")),
            ("a.hotdesk.localhost.:3000", session("a")),
            ("hotdesk.localhost:3000", Request::Names),
            ("localhost:3000", Request::Local),
            ("127.0.0.1", Request::Local),
            ("[::1]:3000", Request::Local),
            ("[::1]", Request::Local),
            ("example.org", Request::Foreign),
            ("foobar.localhost:5256", Request::Foreign),
            ("a.foobar.localhost", Request::Foreign),
            ("a.hotdesk.localhost.example.org", Request::Foreign),
            ("nothotdesk.localhost", Request::Foreign),
            ("my-hotdesk.localhost:3000", Request::Foreign),
            ("a.my-hotdesk.localhost", Request::Foreign),
            ("a.hotdesk.localhost..", Request::Unclear),
            ("a.hotdesk.localhost/x", Request::Unclear),
            ("", Request::Foreign),
            ("a.b.hotdesk.localhost", Request::Unclear),
            (".hotdesk.localhost", Request::Unclear),
            ("a_b.hotdesk.localhost", Request::Unclear),
            ("a@b.hotdesk.localhost", Request::Unclear),
            ("a.hotdesk.localhost, b.hotdesk.localhost", Request::Unclear),
            ("a.hotdesk.localhost:3000:3000", Request::Unclear),
            ("ä.hotdesk.localhost", Request::Unclear),
        ] {
            assert_eq!(with_host(host), Some(expected), "{host}");
        }
        let long = format!("{}.hotdesk.localhost", "a".repeat(64));
        assert_eq!(with_host(&long), Some(Request::Unclear));
    }

    #[test]
    fn what_programs_could_understand_differently_is_refused() {
        for lines in [
            "Host: a.hotdesk.localhost\r\nHost: b.hotdesk.localhost",
            "Host: a.hotdesk.localhost\r\nhost: localhost",
            "Host: localhost\r\nHost : a.hotdesk.localhost",
            "Host: localhost\r\n Host: a.hotdesk.localhost",
            "Host: a.hotdesk.localhost\r\n\tb",
            "Host: localhost\r\nX: y\rHost: a.hotdesk.localhost",
            "Host: a.hotdesk.localhost\0.example.org",
            "Host: a.hotdesk.localhost\r\nno colon",
            "Host: a.hotdesk.localhost\r\n: empty",
        ] {
            let head = format!("GET / HTTP/1.1\r\n{lines}\r\n\r\n");
            assert_eq!(parse(head.as_bytes()), Some(Request::Unclear), "{lines:?}");
            // The server decides about its own.
            for name in ["other", "my-hotdesk"] {
                let other = head.replace("hotdesk", name);
                assert_eq!(parse(other.as_bytes()), Some(Request::Foreign), "{other:?}");
            }
        }
    }

    #[test]
    fn a_whole_url_must_fit() {
        let request = |url: &str, host: &str| {
            parse(format!("GET {url} HTTP/1.1\r\n{host}\r\n\r\n").as_bytes()).unwrap()
        };
        let host = "Host: a.hotdesk.localhost:3000";
        let url = "http://a.hotdesk.localhost:3000/x";
        assert_eq!(request(url, host), session("a"));
        assert_eq!(request(url, "X: y"), Request::Unclear);
        assert_eq!(request(url, "Host: localhost"), Request::Unclear);
        assert_eq!(request("http://localhost/", host), Request::Unclear);
        let other = request("http://example.org", "Host: example.org");
        assert_eq!(other, Request::Foreign);
        // In a path, it is only text.
        assert_eq!(request("/http://b.hotdesk.localhost/", host), session("a"));
    }

    #[test]
    fn the_head_has_to_be_complete() {
        let head = b"GET / HTTP/1.1\r\nHost: a.hotdesk.localhost\r\n\r\n";
        for length in 0..head.len() {
            assert_eq!(parse(&head[..length]), None, "{length}");
        }
        assert_eq!(parse(head), Some(session("a")));
        // Some only send this at the end of a line.
        let short = b"GET / HTTP/1.0\nHost: a.hotdesk.localhost\n\n";
        assert_eq!(parse(short), Some(session("a")));
        assert_eq!(parse(b"GET / HTTP/1.0\r\n\r\n"), Some(Request::Foreign));
    }

    #[test]
    fn other_protocols_are_recognised_at_once() {
        for data in [
            &b"\x16\x03\x01"[..],
            b"\0\0\0\x08\x04\xd2\x16\x2f",
            b"SSH-2.0-OpenSSH_10\r\n",
            b"*1\r\n$4\r\nPING\r\n",
            b"PING\r\n",
            b"get key\r\n",
            b"JDWP-Handshake",
            b"PRI * HTTP/2.0\r\n\r\nSM\r\n\r\n",
            b"GET /\r\n",
            b"GET a b HTTP/1.1\r\n",
            &[b'A'; 31],
            b"\n",
        ] {
            assert_eq!(parse(data), Some(Request::Other), "{data:?}");
        }
        assert!(is_http(b"GET / HTTP/1.1\r\nHo"));
        assert!(!is_http(b"GET / HTTP/1.1"));
        assert!(!is_http(b"HELLO"));
    }
}

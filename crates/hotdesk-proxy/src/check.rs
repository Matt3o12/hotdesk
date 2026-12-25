//! Finds out whether a VM could reach a server, without a VM.

use std::{
    fmt,
    io::{Error, ErrorKind},
    sync::mpsc,
    thread::Builder,
    time::{Duration, Instant},
};

use crate::connect::{UnknownName, connect};

/// Why there is no connection
#[derive(Debug)]
pub enum Unreachable {
    UnknownName,
    Refused,
    /// There was no answer in this time.
    Silent(Duration),
    Other(Error),
}

impl From<Error> for Unreachable {
    fn from(error: Error) -> Self {
        if matches!(error.get_ref(), Some(inner) if inner.is::<UnknownName>()) {
            return Self::UnknownName;
        }
        match error.kind() {
            ErrorKind::ConnectionRefused => Self::Refused,
            _ => Self::Other(error),
        }
    }
}

impl fmt::Display for Unreachable {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Self::UnknownName => write!(f, "no address was found for this name"),
            Self::Refused => write!(f, "the connection was refused"),
            Self::Silent(time) => write!(f, "no answer within {} seconds", time.as_secs()),
            Self::Other(error) => error.fmt(f),
        }
    }
}

/// Connects to all servers at the same time, as for a VM, and sends nothing. The results have the order of the servers.
/// This takes no longer than `limit`.
pub fn check(servers: &[(&str, u16)], limit: Duration) -> Vec<Result<(), Unreachable>> {
    let deadline = Instant::now() + limit;
    let answers: Vec<_> = servers
        .iter()
        .map(|&(host, port)| {
            let (sender, answer) = mpsc::channel();
            let host = host.to_owned();
            // Nothing can interrupt the search for a name. A thread that takes too long is left behind.
            Builder::new().spawn(move || {
                let _ = sender.send(connect(&host, port).map(drop));
            })?;
            Ok(answer)
        })
        .collect();
    let results = answers.into_iter().map(|answer| {
        let left = deadline.saturating_duration_since(Instant::now());
        match answer.map_err(Unreachable::Other)?.recv_timeout(left) {
            Ok(result) => result.map_err(Unreachable::from),
            Err(_) => Err(Unreachable::Silent(limit)),
        }
    });
    results.collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;

    #[test]
    fn each_server_has_its_own_result() {
        let server = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = server.local_addr().unwrap().port();
        // Too long for a name, so nobody is asked for it.
        let unknown = "x".repeat(64);
        let servers = [("127.0.0.1", port), ("127.0.0.1", 1), (&*unknown, 1)];
        let results = check(&servers, Duration::from_secs(30));
        assert!(
            matches!(
                results.as_slice(),
                [
                    Ok(()),
                    Err(Unreachable::Refused),
                    Err(Unreachable::UnknownName)
                ]
            ),
            "{results:?}"
        );
        // It was only opened.
        let (mut connection, _) = server.accept().unwrap();
        assert_eq!(
            std::io::Read::read(&mut connection, &mut [0; 1]).unwrap(),
            0
        );
    }

    #[test]
    fn nobody_waits_longer_than_the_limit() {
        let results = check(&[("127.0.0.1", 1); 3], Duration::ZERO);
        assert_eq!(results.len(), 3);
        for result in results {
            // One can be fast enough.
            assert!(
                matches!(result, Err(Unreachable::Silent(_) | Unreachable::Refused)),
                "{result:?}"
            );
        }
    }
}

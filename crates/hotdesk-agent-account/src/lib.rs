//! What is known about an agent's login and its server before a session. This does not know which agent it is.

use std::{fmt, net::IpAddr};

/// The name of the VM for itself
const VM: &str = "hotdesk";

/// Never contains a part of the login.
#[derive(Debug, PartialEq, Eq)]
pub struct Account {
    /// Whether there is one. Nobody has tried it.
    pub has_login: bool,
    pub api: Api,
}

/// Where a session looks for the API of the agent
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Api {
    /// Nothing names another place.
    Usual,
    At(Address),
    /// At a cloud provider, which has servers and logins of its own
    Cloud,
    /// In the VM itself. If that looks like a mistake, the user is warned about it.
    InVm,
    /// The name has letters that would have to be translated for the DNS.
    NotAscii,
    /// The user has named something that is no address of a server.
    Unusable,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Address {
    pub host: String,
    pub port: u16,
}

impl Address {
    /// The server in a URL. The rest of the URL can contain a password, so it is left out.
    pub fn from_url(url: &str) -> Option<Self> {
        let usual_port = match url.split_once("://")?.0.to_ascii_lowercase().as_str() {
            "https" => 443,
            "http" => 80,
            _ => return None,
        };
        let (host, port) = host_and_port(url);
        let is_plain = |c: char| c.is_ascii_alphanumeric() || "-._:".contains(c);
        if host.is_empty() || !host.chars().all(is_plain) {
            return None;
        }
        let port = match port {
            "" => usual_port,
            port => port.parse().ok()?,
        };
        Some(Self {
            host: host.to_owned(),
            port,
        })
    }
}

impl Api {
    pub fn from_url(url: &str) -> Self {
        let host = host_and_port(url).0;
        match Address::from_url(url) {
            Some(address) if address.host.eq_ignore_ascii_case(VM) => Self::InVm,
            Some(address) => Self::At(address),
            None if url.contains("://") && !host.is_ascii() => Self::NotAscii,
            None => Self::Unusable,
        }
    }
}

impl fmt::Display for Address {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        let Self { host, port } = self;
        if host.contains(':') {
            write!(f, "[{host}]:{port}")
        } else {
            write!(f, "{host}:{port}")
        }
    }
}

/// The parts of a URL that say which server it means. The port is empty if there is none.
fn host_and_port(url: &str) -> (&str, &str) {
    let rest = url.split_once("://").map_or(url, |(_, rest)| rest);
    let address = rest.split(['/', '?', '#']).next().unwrap_or_default();
    let address = address.rsplit('@').next().unwrap_or_default();
    let (host, rest) = match address.strip_prefix('[') {
        Some(address) => address.split_once(']').unwrap_or((address, "")),
        None => address.split_at(address.find(':').unwrap_or(address.len())),
    };
    (host, rest.strip_prefix(':').unwrap_or(rest))
}

/// Whether a URL leads to the computer itself.
pub fn is_local(url: &str) -> bool {
    let host = host_and_port(url).0.to_ascii_lowercase();
    // A full name can end with a dot.
    let host = host.strip_suffix('.').unwrap_or(&host);
    match host.parse::<IpAddr>() {
        Ok(address) => address.is_loopback() || address.is_unspecified(),
        Err(_) => host == "localhost" || host.ends_with(".localhost"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn some_servers_are_not_looked_for() {
        assert_eq!(Api::from_url("http://HotDesk:9"), Api::InVm);
        assert_eq!(Api::from_url("https://münchen.example"), Api::NotAscii);
        assert_eq!(Api::from_url("münchen"), Api::Unusable);
    }

    #[test]
    fn only_the_server_of_a_url_is_shown() {
        for (url, expected) in [
            ("https://example.com", "example.com:443"),
            (
                "HTTP://me:sk-secret@example.com/sk-secret?a#b",
                "example.com:80",
            ),
            ("https://10.0.0.1:8443/v1", "10.0.0.1:8443"),
            ("http://[fd00::1]:80", "[fd00::1]:80"),
            ("https://[fd00::1]", "[fd00::1]:443"),
        ] {
            let address = Address::from_url(url).unwrap();
            assert_eq!(address.to_string(), expected);
        }
        for url in [
            "",
            "example.com",
            "ftp://example.com",
            "https://",
            "https://a:b",
            "https://a:99999",
            "https://a b",
        ] {
            assert_eq!(Address::from_url(url), None, "{url}");
        }
    }
}

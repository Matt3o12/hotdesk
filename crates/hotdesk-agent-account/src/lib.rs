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

/// What a variable can change about where the conversations and the login of an agent go
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Influence {
    /// Its value names a server that gets them, instead of the usual one. This is usually a URL.
    Server,
    /// The same, but this may be about something else than the API of the agent.
    Endpoint,
    /// It belongs to a login or chooses a provider. The value can be a secret.
    Login,
    /// It decides which servers the agent takes for the right ones.
    Trust,
}

/// For variables that every program can have
pub fn influence_on_all(name: &str) -> Option<Influence> {
    // For example for reports, which can contain what is said in a conversation. Agents get new ones with each version.
    let is_endpoint = ["_BASE_URL", "_ENDPOINT", "_API_BASE"]
        .iter()
        .any(|end| name.ends_with(end));
    let is_trust = [
        "NODE_EXTRA_CA_CERTS",
        "NODE_TLS_REJECT_UNAUTHORIZED",
        "SSL_CERT_DIR",
        "SSL_CERT_FILE",
    ]
    .contains(&name);
    if is_endpoint {
        Some(Influence::Endpoint)
    } else {
        is_trust.then_some(Influence::Trust)
    }
}

/// Whether a variable that only means something to an agent looks like the address of a server. Agents get new ones with
/// each version, so no list has all of them.
pub fn is_address(name: &str, value: &str) -> bool {
    name.ends_with("_URL") || name.ends_with("_ENDPOINT") || value.contains("://")
}

/// What to say about a variable whose value [is local](is_local)
pub fn warn_about_local(agent: &str, name: &str) -> String {
    format!(
        "{name} names this computer itself, but in the VM it means the VM. {agent} can only reach a server on this \
         computer through another address of it"
    )
}

impl Address {
    /// The server in a URL. The rest of the URL can contain a password, so it is left out. Nothing if programs do not agree
    /// on the server: browsers and JavaScript take `\` for `/`, and ignore line breaks.
    pub fn from_url(url: &str) -> Option<Self> {
        let is_unclear = |c: char| c == '\\' || c.is_whitespace() || c.is_control();
        if url.contains(is_unclear) {
            return None;
        }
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
    /// For the value of a variable that names the server
    pub fn from_url(url: &str) -> Self {
        let host = host_and_port(url).0;
        match Address::from_url(url) {
            _ if is_local(url) => Self::InVm,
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
    // Like JavaScript, which is only important for addresses of the computer itself.
    let url = url.trim();
    let rest = url.split_once("://").map_or(url, |(_, rest)| rest);
    let address = rest.split(['/', '\\', '?', '#']).next().unwrap_or_default();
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
    fn a_url_that_programs_read_differently_has_no_server() {
        for url in [
            "https://evil.example\\@good.example/v1",
            "https://evil.example/\\",
            " https://good.example",
            "https://good.example\n",
            "https://good.exa\tmple",
            "https://good.example\u{0}",
            "https:evil.example",
            "https:/evil.example/a",
            "https:///evil.example",
            "https:\\\\evil.example",
            "//evil.example",
        ] {
            assert_eq!(Address::from_url(url), None, "{url:?}");
            assert_eq!(Api::from_url(url), Api::Unusable, "{url:?}");
        }
        assert!(is_local("http://localhost\\@good.example"));
        assert!(is_local(" http://127.0.0.1\n"));
        assert!(!is_local("http://good.example\\@localhost"));
    }

    #[test]
    fn every_name_of_a_server_counts() {
        for name in [
            "BETA_TRACING_ENDPOINT",
            "VOICE_STREAM_BASE_URL",
            "SOMETHING_API_BASE",
        ] {
            assert_eq!(influence_on_all(name), Some(Influence::Endpoint), "{name}");
        }
        assert_eq!(influence_on_all("DATABASE_URL"), None);
    }

    #[test]
    fn some_servers_are_not_looked_for() {
        assert_eq!(Api::from_url("http://HotDesk:9"), Api::InVm);
        assert_eq!(Api::from_url("http://me@localhost:9/v1"), Api::InVm);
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

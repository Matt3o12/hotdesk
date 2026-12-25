//! What is known about Claude's login and its server before a session.

use std::{ffi::OsString, fmt, path::Path};

use serde_json::Value;

use crate::{Content, Section, TOKEN, read, variables};

/// Logins in the environment
const LOGINS: &[&str] = &[TOKEN, "ANTHROPIC_API_KEY", "ANTHROPIC_AUTH_TOKEN"];

/// Of a file with a login. Claude also keeps other things there.
const MAX_FILE: u64 = 64 << 20;

/// The name of the VM for itself
const VM: &str = "hotdesk";

/// A command that prints a login. Settings only contain it if the VM has the program.
const HELPER: &str = "apiKeyHelper";

/// Never contains a part of the login.
#[derive(Debug, PartialEq, Eq)]
pub struct Account {
    /// Whether there is one. Nobody has tried it.
    pub has_login: bool,
    pub api: Api,
}

/// Where a session looks for Claude's API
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
    pub fn usual() -> Self {
        Self {
            host: "api.anthropic.com".to_owned(),
            port: 443,
        }
    }

    /// The server in a URL. The rest of the URL can contain a password, so it is left out.
    pub fn from_url(url: &str) -> Option<Self> {
        let usual_port = match url.split_once("://")?.0.to_ascii_lowercase().as_str() {
            "https" => 443,
            "http" => 80,
            _ => return None,
        };
        let (host, port) = variables::host_and_port(url);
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
    fn from_url(url: &str) -> Self {
        let host = variables::host_and_port(url).0;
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

impl Section {
    /// `variables` are all of the session. Nothing if the settings are not known, because they can decide about
    /// everything here.
    pub fn account(&self, variables: &[(String, OsString)]) -> Option<Account> {
        if self.has_unknown_settings {
            return None;
        }
        let settings = self.settings.as_ref();
        let of_settings = settings.and_then(|settings| settings.get("env")?.as_object());
        let of_settings = of_settings.into_iter().flatten();
        let of_settings = of_settings.filter_map(|(name, value)| {
            Some((name.as_str(), OsString::from(&*variables::text(value)?)))
        });
        // Claude replaces those of the session with those in its settings.
        let mut all: Vec<(&str, OsString)> = of_settings.collect();
        for (name, value) in variables {
            if !all.iter().any(|(other, _)| other == name) {
                all.push((name, value.clone()));
            }
        }
        all.retain(|(_, value)| !value.is_empty());

        let has_helper = settings.is_some_and(|settings| {
            let helper = settings.get(HELPER).and_then(Value::as_str);
            helper.is_some_and(|helper| !helper.is_empty())
        });
        let url = all.iter().find(|(name, _)| variables::is_base_url(name));
        let url = url.map(|(name, value)| (name, value.to_string_lossy()));
        Some(Account {
            has_login: self.logins.iter().any(|(file, key)| contains(file, key))
                || has_helper
                || all.iter().any(|(name, _)| LOGINS.contains(name)),
            api: if all
                .iter()
                .any(|(name, value)| variables::is_cloud(name, value))
            {
                Api::Cloud
            } else {
                match url {
                    None => Api::Usual,
                    Some((name, url)) if variables::is_local_api(name, &url) => Api::InVm,
                    Some((_, url)) => Api::from_url(&url),
                }
            },
        })
    }
}

/// Whether the file has something at this key. An agent could have written the file, so links do not count, and nothing
/// else about it is of interest.
fn contains(file: &Path, key: &str) -> bool {
    let Ok(Content::File(content)) = read(file, MAX_FILE) else {
        return false;
    };
    let content: Option<Value> = serde_json::from_slice(&content).ok();
    match content.as_ref().and_then(|content| content.get(key)) {
        Some(Value::String(text)) => !text.is_empty(),
        Some(Value::Object(entries)) => !entries.is_empty(),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::{fs, os::unix::fs::symlink};

    fn account(settings: Option<Value>, variables: &[(&str, &str)]) -> Account {
        let section = Section {
            settings,
            ..Section::default()
        };
        let variables = variables.iter();
        let variables = variables.map(|(name, value)| ((*name).to_owned(), value.into()));
        section.account(&variables.collect::<Vec<_>>()).unwrap()
    }

    #[test]
    fn a_login_can_be_in_several_places() {
        assert!(!account(None, &[("ANTHROPIC_MODEL", "x"), (TOKEN, "")]).has_login);
        for name in LOGINS {
            assert!(account(None, &[(name, "x")]).has_login);
            let settings = json!({ "env": { *name: "x" } });
            assert!(account(Some(settings), &[]).has_login);
            // Claude takes this for no login.
            let settings = json!({ "env": { *name: "" } });
            assert!(!account(Some(settings), &[(name, "x")]).has_login);
        }
        assert!(account(Some(json!({ "apiKeyHelper": "x" })), &[]).has_login);
    }

    #[test]
    fn a_file_only_counts_with_a_login_in_it() {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("file");
        assert!(!contains(&file, "key"));
        for (content, expected) in [
            ("", false),
            ("{", false),
            ("[]", false),
            (r#"{"mcpOAuth": {"a": 1}}"#, false),
            (r#"{"key": null}"#, false),
            (r#"{"key": ""}"#, false),
            (r#"{"key": {}}"#, false),
            (r#"{"key": "sk"}"#, true),
            (r#"{"key": {"accessToken": "sk"}}"#, true),
        ] {
            fs::write(&file, content).unwrap();
            assert_eq!(contains(&file, "key"), expected, "{content}");
        }
        let link = folder.path().join("link");
        symlink(&file, &link).unwrap();
        assert!(!contains(&link, "key"));
    }

    #[test]
    fn numbers_and_booleans_are_text() {
        let api = |value| {
            let settings = json!({ "env": { "CLAUDE_CODE_USE_BEDROCK": value } });
            account(Some(settings), &[]).api
        };
        for value in [json!(1), json!(true), json!("1")] {
            assert_eq!(api(value), Api::Cloud);
        }
        for value in [json!(0), json!(false), json!(null)] {
            assert_eq!(api(value), Api::Usual);
        }
    }

    #[test]
    fn some_servers_are_not_looked_for() {
        assert_eq!(Api::from_url("http://HotDesk:9"), Api::InVm);
        assert_eq!(Api::from_url("https://münchen.example"), Api::NotAscii);
        assert_eq!(Api::from_url("münchen"), Api::Unusable);
    }

    #[test]
    fn the_settings_decide_about_the_server() {
        let name = "ANTHROPIC_BASE_URL";
        let at = |url| Api::At(Address::from_url(url).unwrap());
        assert_eq!(account(None, &[]).api, Api::Usual);
        assert_eq!(account(None, &[(name, "")]).api, Api::Usual);
        assert_eq!(account(None, &[(name, "http://a")]).api, at("http://a"));
        let settings = |url| Some(json!({ "env": { name: url } }));
        let variables = [(name, "http://a")];
        assert_eq!(
            account(settings("http://b"), &variables).api,
            at("http://b")
        );
        let local = account(settings("http://localhost:1"), &variables);
        assert_eq!(local.api, Api::InVm);
        assert_eq!(account(settings("sk-x"), &variables).api, Api::Unusable);
        let cloud = [variables[0], ("CLAUDE_CODE_USE_VERTEX", "1")];
        assert_eq!(account(None, &cloud).api, Api::Cloud);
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

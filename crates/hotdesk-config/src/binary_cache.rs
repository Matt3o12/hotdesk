//! A binary cache for Nix.

use std::collections::BTreeSet;

use serde::Deserialize;
use toml::Value;

use crate::entry::Entry;

/// Both values are safe in Nix's own settings, where spaces separate them and lines end them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BinaryCache {
    pub url: String,
    pub public_keys: Vec<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
pub struct Table {
    url: String,
    public_keys: BTreeSet<String>,
    login: Option<Value>,
}

const NO_LOGIN: &str =
    "logins for binary caches are not possible yet. Only those that need none work";

impl Entry for BinaryCache {
    const EXPECTED: &str = "a table with 'url' and 'public-keys'";
    type Table = Table;

    fn short(_text: &str) -> Result<Self, String> {
        Err(format!("{} is needed here", Self::EXPECTED))
    }

    fn long(table: Table) -> Result<Self, String> {
        let Table {
            url,
            public_keys,
            login,
        } = table;
        if login.is_some() {
            return Err(NO_LOGIN.to_owned());
        }
        check_url(&url)?;
        if public_keys.is_empty() {
            return Err("'public-keys' needs at least one key".to_owned());
        }
        if let Some(key) = public_keys.iter().find(|key| !is_key(key)) {
            return Err(format!(
                "'{}' is no public key of a binary cache. They look like name:AbC...=",
                key.escape_debug()
            ));
        }
        Ok(Self {
            url,
            public_keys: public_keys.into_iter().collect(),
        })
    }
}

fn check_url(url: &str) -> Result<(), String> {
    let rest = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"));
    let host = rest.map(|rest| rest.split('/').next().unwrap_or_default());
    let host = host
        .filter(|host| !host.is_empty())
        .ok_or("the URL has to start with https:// or http:// and a host")?;
    if host.contains('@') {
        return Err(format!("the URL contains a login, but {NO_LOGIN}"));
    }
    // Nix has settings of its own after a question mark, such as one that turns off signatures.
    let is_allowed = |c: char| c.is_ascii_graphic() && !"?#\"\\".contains(c);
    if !url.chars().all(is_allowed) {
        return Err("the URL cannot contain spaces, special characters, '?' or '#'".to_owned());
    }
    Ok(())
}

/// Nix does not work at all with a key that it cannot read. In its settings, a `#` starts a comment.
fn is_key(key: &str) -> bool {
    let Some((name, key)) = key.split_once(':') else {
        return false;
    };
    let is_letter = |c: char| c.is_ascii_alphanumeric() || c == '+' || c == '/';
    !name.is_empty()
        && name.chars().all(|c| c.is_ascii_alphanumeric() || "._-".contains(c))
        // 32 bytes
        && key.len() == 44
        && key.strip_suffix('=').is_some_and(|key| key.chars().all(is_letter))
}

#[cfg(test)]
mod tests {
    use crate::Layer;

    const KEY: &str = "main:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=";

    fn parse(url: &str, keys: &str, more: &str) -> Result<Layer, String> {
        let content = format!("[nix.caches.a]\nurl = \"{url}\"\npublic-keys = [{keys}]\n{more}");
        Layer::parse(&content).map_err(|error| format!("{error:#}"))
    }

    #[test]
    fn a_cache_needs_an_url_and_a_key() {
        let key = format!("\"{KEY}\"");
        for url in [
            "https://a.example",
            "http://127.0.0.1:80/a/b",
            "https://a/@b",
        ] {
            let layer = parse(url, &key, "").unwrap();
            let cache = layer.nix.caches["a"].0.as_ref().unwrap();
            assert_eq!(
                (cache.url.as_str(), &*cache.public_keys),
                (url, &[KEY.to_owned()][..])
            );
        }
        for (url, expected) in [
            ("cache.example.org", "has to start with"),
            ("file:///a", "has to start with"),
            ("https:///a", "has to start with"),
            ("https://me:secret@a", "contains a login"),
            ("https://a?trusted=true", "cannot contain"),
            ("https://a https://b", "cannot contain"),
            ("https://a\\nsandbox = false", "cannot contain"),
        ] {
            let error = parse(url, &key, "").unwrap_err();
            assert!(error.contains(expected), "{url}: {error}");
        }
        for keys in ["", "\"main\"", "\":x\"", "\"main:short=\"", "\"a b:x\""] {
            assert!(
                parse("https://a", keys, "").unwrap_err().contains("key"),
                "{keys}"
            );
        }
        for (name, is_possible) in [
            ("cache.example.org-1", true),
            ("my_Cache", true),
            ("a#b", false),
            ("a b", false),
            ("a/b", false),
            ("", false),
        ] {
            let key = KEY.replace("main", name);
            let result = parse("https://a", &format!("\"{key}\""), "");
            assert_eq!(result.is_ok(), is_possible, "{key}");
        }
    }

    #[test]
    fn logins_come_later() {
        let key = format!("\"{KEY}\"");
        for login in ["{ file = \"~/a\" }", "\"secret\""] {
            let error = parse("https://a", &key, &format!("login = {login}")).unwrap_err();
            assert!(error.contains("not possible yet"), "{error}");
        }
        assert!(Layer::parse("[nix.caches]\na = \"https://a\"").is_err());
        assert!(Layer::parse("[nix.caches]\na = false").is_ok());
        assert!(Layer::parse("[nix]\nenable = false").is_err());
    }
}

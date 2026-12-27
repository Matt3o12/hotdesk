use anyhow::{Context, Result, ensure};
use hotdesk_release::Version;
use serde::Deserialize;

#[derive(Deserialize)]
struct Manifest {
    version: String,
    url: String,
    sha512: String,
}

/// What Google says about the newest version for one platform
#[derive(Debug, PartialEq, Eq)]
pub struct Newest {
    pub version: Version,
    pub url: String,
    /// SHA-512, in small letters
    pub checksum: String,
}

/// Reads a description that nobody has signed. The program can only be at an address that starts with `downloads`.
pub fn read(manifest: &[u8], downloads: &str) -> Result<Newest> {
    let Manifest {
        version,
        url,
        sha512,
    } = serde_json::from_slice(manifest).context("cannot read the description of the version")?;
    let is_hex = |b: u8| matches!(b, b'0'..=b'9' | b'a'..=b'f');
    let version = Version::parse(&version);
    let version = version.filter(|_| sha512.len() == 128 && sha512.bytes().all(is_hex));
    let version = version.context(
        "the description of the newest version contains something that this hotdesk does not know",
    )?;
    ensure!(
        is_below(&url, downloads),
        "the newest version should come from {url:?}, but hotdesk only accepts addresses that start with {downloads}"
    );
    Ok(Newest {
        version,
        url,
        checksum: sha512,
    })
}

/// Whether the address cannot lead anywhere else, also not with `..` or characters that programs understand in
/// different ways.
fn is_below(url: &str, start: &str) -> bool {
    let is_plain = |c: char| c.is_ascii_alphanumeric() || "-._/".contains(c);
    url.strip_prefix(start).is_some_and(|path| {
        let mut parts = path.split('/');
        path.chars().all(is_plain) && parts.all(|part| !["", ".", ".."].contains(&part))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const START: &str = "https://site/files/";

    fn with(from: &str, to: &str) -> Result<Newest> {
        let text = r#"{"version": "1.6.4", "url": "https://site/files/1.6.4-46/cli.tar.gz", "sha512": "SUM", "more": 1}"#;
        let text = text.replace("SUM", &"0a".repeat(64));
        assert!(text.contains(from));
        read(text.replace(from, to).as_bytes(), START)
    }

    #[test]
    fn a_version_has_an_address_and_a_checksum() {
        let newest = with("1.6.4", "1.6.5").unwrap();
        assert_eq!(newest.version.as_str(), "1.6.5");
        assert_eq!(newest.url, "https://site/files/1.6.5-46/cli.tar.gz");
        assert_eq!(newest.checksum, "0a".repeat(64));
    }

    #[test]
    fn nothing_else_is_accepted() {
        for (from, to) in [
            (r#""version": "1.6.4""#, r#""version": "../1.6.4""#),
            (r#""version": "1.6.4""#, r#""version": "1.6""#),
            ("0a0a", "0A0a"),
            ("0a0a", "0a"),
            ("sha512", "sha256"),
            ("https://", "http://"),
            ("https://site/", "https://site.example.com/"),
            ("https://site/", "https://site@example.com/"),
            ("files/", "other/"),
            ("files/", "files/../other/"),
            ("files/", "files/%2e%2e/other/"),
            ("files/", "files//"),
            ("cli.tar.gz", "cli.tar.gz?a=b"),
            ("cli.tar.gz", r"cli.tar.gz\n"),
            ("cli.tar.gz", ""),
        ] {
            assert!(with(from, to).is_err(), "{to}");
        }
    }
}

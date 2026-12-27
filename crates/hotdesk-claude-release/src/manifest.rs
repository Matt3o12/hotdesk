use std::collections::BTreeMap;

use anyhow::{Context, Result, ensure};
use hotdesk_release::Version;
use serde::Deserialize;

/// The only name that hotdesk knows how to unpack
const BINARY: &str = "claude.zst";

/// Claude is far smaller. More is a mistake, or somebody wants to fill the disk.
const MAX_SIZE: u64 = 1 << 30;

#[derive(Deserialize)]
struct Manifest {
    version: String,
    platforms: BTreeMap<String, Binary>,
}

/// What the vendor says about the program for one platform
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Binary {
    #[serde(rename = "binary")]
    pub name: String,
    /// SHA-256, in small letters
    pub checksum: String,
    pub size: u64,
}

/// Reads a manifest whose signature is right. It can still be the one of another version, which somebody would like the
/// user to have instead.
pub fn binary(manifest: &[u8], version: &Version, platform: &str) -> Result<Binary> {
    let mut manifest: Manifest =
        serde_json::from_slice(manifest).context("cannot read the description of the version")?;
    ensure!(
        manifest.version == version.as_str(),
        "the server has sent the description of version {} instead of {version}",
        manifest.version
    );
    let binary = manifest
        .platforms
        .remove(platform)
        .with_context(|| format!("version {version} does not exist for {platform}"))?;
    let is_hex = |b: u8| matches!(b, b'0'..=b'9' | b'a'..=b'f');
    ensure!(
        binary.name == BINARY
            && (1..=MAX_SIZE).contains(&binary.size)
            && binary.checksum.len() == 64
            && binary.checksum.bytes().all(is_hex),
        "the description of version {version} contains something that this hotdesk does not know"
    );
    Ok(binary)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(from: &str, to: &str) -> Result<Binary> {
        let text = r#"{"version": "1.2.3", "commit": "x", "platforms": {"linux-arm64":
            {"binary": "claude.zst", "checksum": "SUM", "size": 5, "bundle": {}}}}"#;
        let text = text.replace("SUM", &"0a".repeat(32));
        assert!(text.contains(from));
        let version = Version::parse("1.2.3").unwrap();
        binary(text.replace(from, to).as_bytes(), &version, "linux-arm64")
    }

    #[test]
    fn only_what_was_asked_for_counts() {
        assert_eq!(read("\"x\"", "\"y\"").unwrap().size, 5);
        for (from, to) in [
            ("1.2.3", "1.2.2"),
            ("linux-arm64", "linux-x64"),
            ("claude.zst", "../claude.zst"),
            ("claude.zst", "claude"),
            ("0a0a", "0A0a"),
            ("0a0a", "0a"),
            (": 5", ": 0"),
            (": 5", ": -5"),
            (": 5", ": 99999999999"),
            ("{\"version", "[\"version"),
        ] {
            assert!(read(from, to).is_err(), "{to}");
        }
    }
}

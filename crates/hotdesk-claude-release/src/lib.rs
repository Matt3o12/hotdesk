//! Installs what Claude's vendor has published and signed.
//!
//! The vendor signs a description of each version, which contains the checksum of the program. hotdesk brings the key,
//! so neither the server nor the connection has to be trusted. A program is only unpacked once its checksum is right,
//! and nothing of it runs on the host.
//!
//! See <https://code.claude.com/docs/en/setup> for the key and how the vendor describes this.

mod manifest;
mod version;

use std::{
    env::consts::ARCH,
    fs::{self, File},
    io,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::Duration,
};

use anyhow::{Context, Result, anyhow, bail, ensure};
use hotdesk_archive::Size;
use hotdesk_download::{Missing, Programs, Progress};
use sha2::{Digest, Sha256};

pub use version::{Channel, Version, Wanted};

/// Where the vendor publishes versions
pub const SERVER: &str = "https://downloads.claude.ai/claude-code-releases";

/// Its fingerprint is 31DD DE24 DDFA B679 F42D 7BD2 BAA9 29FF 1A7E CACE.
const KEY: &str = include_str!("claude-code.asc");

/// Where the disk has to be in the VM
pub const FOLDER: &str = "/opt/hotdesk/agent";

/// Starts the program in the VM.
const START: &str = include_str!("claude.sh");

/// Descriptions and signatures have a few kilobytes.
const MAX_TEXT: u64 = 1 << 20;
const MAX_TEXT_TIME: Duration = Duration::from_secs(60);

/// Even a slow connection is done then.
const MAX_TIME: Duration = Duration::from_hours(3);

/// No program is that large. Its signed checksum says nothing about its size when it is unpacked.
const MAX_UNPACKED: u64 = 4 << 30;

/// The place where versions come from, and what is needed to check them
#[derive(Debug, Clone)]
pub struct Vendor {
    /// Usually [`SERVER`]
    pub server: String,
    /// A file with another key than the vendor's
    pub key: Option<PathBuf>,
    pub programs: Programs,
    /// Checks signatures.
    pub sqv: PathBuf,
}

impl Vendor {
    /// Asks which version belongs to a channel.
    ///
    /// Nobody has signed the answer. Somebody in between can only hold back a version, or offer another one that the
    /// vendor has signed.
    pub fn newest(&self, channel: Channel, stopped: &dyn Fn() -> bool) -> Result<Version> {
        let answer = self.text(channel.name(), stopped)?;
        str::from_utf8(&answer)
            .ok()
            .and_then(|answer| Version::parse(answer.trim_ascii()))
            .with_context(|| {
                format!(
                    "{}/{} does not contain a version",
                    self.server,
                    channel.name()
                )
            })
    }

    /// Creates a disk with this version at `target`. The folder in which that is also gets other files.
    pub fn create_disk(
        &self,
        version: &Version,
        target: &Path,
        mke2fs: &Path,
        started: &dyn Fn(u64),
        progress: Progress,
    ) -> Result<()> {
        let folder = target.parent().context("the disk has no folder")?;
        let platform = match ARCH {
            // VMs have the processor of the host.
            "aarch64" => "linux-arm64",
            "x86_64" => "linux-x64",
            other => bail!("there is no Claude Code for {other}"),
        };
        let manifest = self
            .manifest(version, folder, progress.stopped)
            .map_err(|error| {
                if error.is::<Missing>() {
                    anyhow!(
                        "Claude Code {version} does not exist, or is too old to have a signature"
                    )
                } else {
                    error
                }
            })?;
        let binary = manifest::binary(&manifest, version, platform)?;

        started(binary.size);
        let packed = folder.join("packed");
        let url = format!("{}/{version}/{platform}/{}", self.server, binary.name);
        self.programs
            .fetch(&url, &packed, binary.size, MAX_TIME, progress)?;
        let mut hash = Sha256::new();
        io::copy(&mut File::open(&packed)?, &mut hash)?;
        ensure!(
            format!("{:x}", hash.finalize()) == binary.checksum,
            "{url} is damaged: it does not have the checksum that the vendor has signed"
        );

        let program = folder.join("program");
        self.programs
            .unpack(&packed, &program, MAX_UNPACKED, progress.stopped)
            .with_context(|| format!("cannot install Claude Code {version}"))?;
        fs::remove_file(&packed)?;
        create_disk(&program, target, mke2fs, progress.stopped)?;
        fs::remove_file(&program)?;
        Ok(())
    }

    /// The description of a version, after its signature was checked
    fn manifest(
        &self,
        version: &Version,
        folder: &Path,
        stopped: &dyn Fn() -> bool,
    ) -> Result<Vec<u8>> {
        let name = format!("{version}/manifest.zst.json");
        let (file, signature) = (folder.join("manifest"), folder.join("signature"));
        let manifest = self.text(&name, stopped)?;
        fs::write(&file, &manifest)?;
        fs::write(&signature, self.text(&format!("{name}.sig"), stopped)?)?;
        let key = if let Some(key) = &self.key {
            key.clone()
        } else {
            let key = folder.join("key");
            fs::write(&key, KEY)?;
            key
        };
        let output = Command::new(&self.sqv)
            .arg("--keyring")
            .arg(key)
            .arg("--signature-file")
            .args([&signature, &file])
            .stdin(Stdio::null())
            .output()
            .with_context(|| format!("cannot run {}", self.sqv.display()))?;
        ensure!(
            output.status.success(),
            "{}/{name} does not have a valid signature of the vendor",
            self.server
        );
        Ok(manifest)
    }

    fn text(&self, name: &str, stopped: &dyn Fn() -> bool) -> Result<Vec<u8>> {
        let url = format!("{}/{name}", self.server);
        self.programs
            .fetch_text(&url, MAX_TEXT, MAX_TEXT_TIME, stopped)
    }
}

fn create_disk(
    program: &Path,
    target: &Path,
    mke2fs: &Path,
    stopped: &dyn Fn() -> bool,
) -> Result<()> {
    let content = File::open(program)?;
    let length = content.metadata()?.len();
    let start = START.len() as u64;
    let mut size = Size::default();
    for bytes in [1, start, length] {
        size.add_file(bytes);
    }
    hotdesk_archive::create_disk(target, size, mke2fs, stopped, |archive| {
        archive.folder("bin")?;
        archive.file("bin/claude", true, start, START.as_bytes())?;
        archive.file("claude", true, length, content)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_script_finds_the_program() {
        assert!(START.contains(&format!("exec {FOLDER}/claude ")));
    }
}

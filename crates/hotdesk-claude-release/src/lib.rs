//! Installs what Claude's vendor has published and signed.
//!
//! The vendor signs a description of each version, which contains the checksum of the program. hotdesk brings the key,
//! so neither the server nor the connection has to be trusted. A program is only unpacked once its checksum is right,
//! and nothing of it runs on the host.
//!
//! See <https://code.claude.com/docs/en/setup> for the key and how the vendor describes this.

mod manifest;

use std::{
    env::consts::ARCH,
    ffi::OsString,
    fs::{self, File},
    io,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::Duration,
};

use anyhow::{Context, Result, anyhow, bail, ensure};
use hotdesk_archive::Size;
use hotdesk_download::{Missing, Programs, Progress};
use hotdesk_release::{Channel, Releases, Version, Wanted};
use sha2::{Digest, Sha256};

/// Where the vendor publishes versions
pub const SERVER: &str = "https://downloads.claude.ai/claude-code-releases";

/// Its fingerprint is 31DD DE24 DDFA B679 F42D 7BD2 BAA9 29FF 1A7E CACE.
const KEY: &str = include_str!("claude-code.asc");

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
pub struct Vendor<T = Host> {
    /// Usually [`SERVER`]
    pub server: String,
    /// A file with another key than the vendor's
    pub key: Option<PathBuf>,
    pub tools: T,
}

/// The programs on the host
#[derive(Debug, Clone)]
pub struct Host {
    pub programs: Programs,
    /// Checks signatures.
    pub sqv: PathBuf,
}

/// Reads what the user has written as the version.
pub fn parse(text: &str) -> Result<Wanted> {
    Wanted::parse(text).with_context(|| {
        format!(
            "'{text}' is not a version of Claude Code. Possible are \"latest\", \"stable\" and numbers like \"2.1.355\""
        )
    })
}

impl Vendor {
    /// Nothing if these are not from [`Releases::arguments`].
    pub fn from_arguments(arguments: Vec<OsString>) -> Option<Self> {
        let [server, key, curl, zstd, sqv] = <[_; 5]>::try_from(arguments).ok()?;
        Some(Self {
            server: server.into_string().ok()?,
            key: Some(key.into()).filter(|key: &PathBuf| !key.as_os_str().is_empty()),
            tools: Host {
                programs: Programs {
                    curl: curl.into(),
                    zstd: zstd.into(),
                },
                sqv: sqv.into(),
            },
        })
    }
}

/// What the programs on the host do for this
pub trait Tools {
    fn text(&self, url: &str, stopped: &dyn Fn() -> bool) -> Result<Vec<u8>>;
    /// Fails if there are more than `size` bytes.
    fn fetch(&self, url: &str, target: &Path, size: u64, progress: Progress) -> Result<()>;
    /// Fails if there are more than `limit` bytes.
    fn unpack(
        &self,
        packed: &Path,
        program: &Path,
        limit: u64,
        stopped: &dyn Fn() -> bool,
    ) -> Result<()>;
    fn is_signed(&self, file: &Path, signature: &Path, key: &Path) -> Result<bool>;
    /// Where the programs are
    fn paths(&self) -> [&Path; 3];
}

impl<T: Tools> Releases for Vendor<T> {
    fn source(&self) -> &'static str {
        "claude"
    }

    /// Nobody has signed the answer. Somebody in between can only hold back a version, or offer another one that the
    /// vendor has signed.
    fn newest(&self, channel: Channel, stopped: &dyn Fn() -> bool) -> Result<Version> {
        let url = format!("{}/{}", self.server, channel.name());
        let answer = self.tools.text(&url, stopped)?;
        str::from_utf8(&answer)
            .ok()
            .and_then(|answer| Version::parse(answer.trim_ascii()))
            .with_context(|| format!("{url} does not contain a version"))
    }

    fn create_disk(
        &self,
        version: &Version,
        target: &Path,
        mke2fs: &Path,
        started: &dyn Fn(Option<u64>),
        progress: Progress,
    ) -> Result<()> {
        let folder = target.parent().context("the disk has no folder")?;
        let program = self.program(version, folder, started, progress)?;
        create_disk(&program, target, mke2fs, progress.stopped)?;
        fs::remove_file(&program)?;
        Ok(())
    }

    fn arguments(&self) -> Vec<OsString> {
        let mut arguments = vec![
            self.server.clone().into(),
            self.key.clone().unwrap_or_default().into(),
        ];
        arguments.extend(self.tools.paths().map(Into::into));
        arguments
    }
}

impl<T: Tools> Vendor<T> {
    /// Puts the program of this version into the folder, after everything about it was checked.
    fn program(
        &self,
        version: &Version,
        folder: &Path,
        started: &dyn Fn(Option<u64>),
        progress: Progress,
    ) -> Result<PathBuf> {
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

        started(Some(binary.size));
        let packed = folder.join("packed");
        let url = format!("{}/{version}/{platform}/{}", self.server, binary.name);
        self.tools.fetch(&url, &packed, binary.size, progress)?;
        let mut hash = Sha256::new();
        io::copy(&mut File::open(&packed)?, &mut hash)?;
        ensure!(
            format!("{:x}", hash.finalize()) == binary.checksum,
            "{url} is damaged: it does not have the checksum that the vendor has signed"
        );

        let program = folder.join("program");
        self.tools
            .unpack(&packed, &program, MAX_UNPACKED, progress.stopped)
            .with_context(|| format!("cannot install Claude Code {version}"))?;
        fs::remove_file(&packed)?;
        Ok(program)
    }

    /// The description of a version, after its signature was checked
    fn manifest(
        &self,
        version: &Version,
        folder: &Path,
        stopped: &dyn Fn() -> bool,
    ) -> Result<Vec<u8>> {
        let url = format!("{}/{version}/manifest.zst.json", self.server);
        let (file, signature) = (folder.join("manifest"), folder.join("signature"));
        let manifest = self.tools.text(&url, stopped)?;
        fs::write(&file, &manifest)?;
        fs::write(&signature, self.tools.text(&format!("{url}.sig"), stopped)?)?;
        let key = if let Some(key) = &self.key {
            key.clone()
        } else {
            let key = folder.join("key");
            fs::write(&key, KEY)?;
            key
        };
        ensure!(
            self.tools.is_signed(&file, &signature, &key)?,
            "{url} does not have a valid signature of the vendor"
        );
        Ok(manifest)
    }
}

impl Tools for Host {
    fn text(&self, url: &str, stopped: &dyn Fn() -> bool) -> Result<Vec<u8>> {
        self.programs
            .fetch_text(url, MAX_TEXT, MAX_TEXT_TIME, stopped)
    }

    fn fetch(&self, url: &str, target: &Path, size: u64, progress: Progress) -> Result<()> {
        self.programs.fetch(url, target, size, MAX_TIME, progress)
    }

    fn unpack(
        &self,
        packed: &Path,
        program: &Path,
        limit: u64,
        stopped: &dyn Fn() -> bool,
    ) -> Result<()> {
        self.programs.unpack(packed, program, limit, stopped)
    }

    fn is_signed(&self, file: &Path, signature: &Path, key: &Path) -> Result<bool> {
        let output = self
            .check(file, signature, key)
            .output()
            .with_context(|| format!("cannot run {}", self.sqv.display()))?;
        Ok(output.status.success())
    }

    fn paths(&self) -> [&Path; 3] {
        [&self.programs.curl, &self.programs.zstd, &self.sqv]
    }
}

impl Host {
    fn check(&self, file: &Path, signature: &Path, key: &Path) -> Command {
        let mut command = Command::new(&self.sqv);
        command
            .arg("--keyring")
            .arg(key)
            .arg("--signature-file")
            .args([signature, file])
            .stdin(Stdio::null());
        command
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
    use std::{
        cell::{Cell, RefCell},
        collections::BTreeMap,
    };

    const MANIFEST: &str = "1.0.0/manifest.zst.json";

    /// SHA-256 of "program"
    const CHECKSUM: &str = "1310ca2c8932dbd118668bd97442558a3e1f546b5e15c69699dfbd6024f548d8";

    /// A server with small programs. A signature is a copy of what it belongs to, and nothing is packed.
    #[derive(Default)]
    struct Site {
        files: BTreeMap<String, String>,
        /// The programs that were unpacked
        unpacked: RefCell<Vec<String>>,
        /// How large they could have been
        limit: Cell<u64>,
        /// The content of the key that was used
        key: RefCell<String>,
    }

    impl Tools for Site {
        fn text(&self, url: &str, _: &dyn Fn() -> bool) -> Result<Vec<u8>> {
            let name = url.strip_prefix("https://site/").unwrap();
            let file = self
                .files
                .get(name)
                .ok_or_else(|| Missing(url.to_owned()))?;
            Ok(file.clone().into())
        }

        fn fetch(&self, url: &str, target: &Path, size: u64, progress: Progress) -> Result<()> {
            let content = self.text(url, progress.stopped)?;
            ensure!(content.len() as u64 <= size, "larger than {size}");
            Ok(fs::write(target, content)?)
        }

        fn unpack(
            &self,
            packed: &Path,
            program: &Path,
            limit: u64,
            _: &dyn Fn() -> bool,
        ) -> Result<()> {
            self.limit.set(limit);
            fs::copy(packed, program)?;
            let content = fs::read_to_string(packed)?;
            self.unpacked.borrow_mut().push(content);
            Ok(())
        }

        fn is_signed(&self, file: &Path, signature: &Path, key: &Path) -> Result<bool> {
            *self.key.borrow_mut() = fs::read_to_string(key)?;
            Ok(fs::read(file)? == fs::read(signature)?)
        }

        fn paths(&self) -> [&Path; 3] {
            ["curl", "zstd", "sqv"].map(Path::new)
        }
    }

    impl Site {
        fn new() -> Self {
            let mut site = Self::default();
            for version in ["1.0.0", "1.0.1"] {
                site.sign(&format!("{version}/manifest.zst.json"), &manifest(version));
                site.write_program(version, "program");
            }
            site
        }

        fn write(&mut self, name: &str, content: &str) {
            self.files.insert(name.to_owned(), content.to_owned());
        }

        fn sign(&mut self, name: &str, content: &str) {
            self.write(name, content);
            self.write(&format!("{name}.sig"), content);
        }

        fn write_program(&mut self, version: &str, content: &str) {
            for platform in ["linux-arm64", "linux-x64"] {
                self.write(&format!("{version}/{platform}/claude.zst"), content);
            }
        }
    }

    /// Returns the content of the program, and the sizes that were announced.
    fn program(vendor: &Vendor<Site>) -> Result<(String, Vec<u64>)> {
        let folder = tempfile::tempdir().unwrap();
        let version = Version::parse("1.0.0").unwrap();
        let sizes = RefCell::new(Vec::new());
        let started = |size: Option<u64>| sizes.borrow_mut().extend(size);
        let progress = Progress {
            done: &|_| {},
            stopped: &|| false,
        };
        let program = vendor.program(&version, folder.path(), &started, progress)?;
        Ok((fs::read_to_string(program)?, sizes.into_inner()))
    }

    fn manifest(version: &str) -> String {
        let binary = format!(r#"{{"binary": "claude.zst", "size": 7, "checksum": "{CHECKSUM}"}}"#);
        format!(
            r#"{{"version": "{version}", "platforms": {{"linux-arm64": {binary}, "linux-x64": {binary}}}}}"#
        )
    }

    fn vendor(tools: Site) -> Vendor<Site> {
        Vendor {
            server: "https://site".into(),
            key: None,
            tools,
        }
    }

    #[test]
    fn a_program_is_checked_with_the_key_of_the_vendor() {
        let mut vendor = vendor(Site::new());
        let expected = ("program".to_owned(), vec![7]);
        assert_eq!(program(&vendor).unwrap(), expected);
        assert_eq!(*vendor.tools.key.borrow(), KEY);
        // The signature says nothing about this size.
        assert_eq!(vendor.tools.limit.get(), 4 << 30);

        let folder = tempfile::tempdir().unwrap();
        let key = folder.path().join("key");
        fs::write(&key, "another").unwrap();
        vendor.key = Some(key);
        assert_eq!(program(&vendor).unwrap(), expected);
        assert_eq!(*vendor.tools.key.borrow(), "another");
    }

    #[test]
    fn nothing_that_is_wrong_is_unpacked() {
        type Change = fn(&mut Site);
        let cases: [(&str, Change); 5] = [
            ("valid signature", |site| {
                site.write(&format!("{MANIFEST}.sig"), "x");
            }),
            // The vendor has signed this one too.
            ("description of version 1.0.1", |site| {
                site.sign(MANIFEST, &manifest("1.0.1"));
            }),
            ("is damaged", |site| site.write_program("1.0.0", "Program")),
            ("larger than 7", |site| {
                site.write_program("1.0.0", "program and more");
            }),
            ("Claude Code 1.0.0 does not exist", |site| {
                site.files.remove(MANIFEST);
            }),
        ];
        for (message, change) in cases {
            let mut site = Site::new();
            change(&mut site);
            let vendor = vendor(site);
            let error = format!("{:#}", program(&vendor).unwrap_err());
            assert!(error.contains(message), "{message}: {error}");
            assert_eq!(vendor.tools.unpacked.into_inner(), [""; 0], "{message}");
        }
    }

    #[test]
    fn a_channel_can_only_name_a_version() {
        let mut vendor = vendor(Site::new());
        let mut newest = |answer: &str| {
            vendor.tools.write("stable", answer);
            vendor.newest(Channel::Stable, &|| false)
        };
        assert_eq!(newest("1.0.1\n").unwrap().as_str(), "1.0.1");
        for answer in ["../../1.0.0", "", "<html>"] {
            let error = newest(answer).unwrap_err().to_string();
            assert_eq!(error, "https://site/stable does not contain a version");
        }
    }

    #[test]
    fn another_process_finds_the_same_place() {
        for key in [None, Some(PathBuf::from("/key"))] {
            let vendor = Vendor {
                server: "https://site".into(),
                key,
                tools: Host {
                    programs: Programs {
                        curl: "/curl".into(),
                        zstd: "/zstd".into(),
                    },
                    sqv: "/sqv".into(),
                },
            };
            let same = Vendor::from_arguments(vendor.arguments()).unwrap();
            assert_eq!(format!("{same:?}"), format!("{vendor:?}"));
        }
        assert!(Vendor::from_arguments(vec!["https://site".into()]).is_none());
    }

    #[test]
    fn a_mistake_in_the_version_is_explained() {
        assert_eq!(parse("2.1.355").unwrap().to_string(), "2.1.355");
        let error = parse("newest").unwrap_err().to_string();
        assert!(error.contains("not a version of Claude Code"), "{error}");
    }

    #[test]
    fn the_script_finds_the_program() {
        assert!(START.contains(&format!("exec {}/claude ", hotdesk_agents::FOLDER)));
    }
}

/// Runs `true` and `false` in the place of sqv.
#[cfg(test)]
mod integration {
    use super::*;

    #[test]
    fn only_a_program_that_succeeds_has_found_a_signature() {
        for (sqv, expected) in [("true", true), ("false", false)] {
            let host = Host {
                programs: Programs {
                    curl: "/missing/curl".into(),
                    zstd: "/missing/zstd".into(),
                },
                sqv: sqv.into(),
            };
            let [file, signature, key] = ["file", "signature", "key"].map(Path::new);
            assert_eq!(host.is_signed(file, signature, key).unwrap(), expected);
            let command = host.check(file, signature, key);
            let words: Vec<_> = command.get_args().collect();
            let expected = ["--keyring", "key", "--signature-file", "signature", "file"];
            assert_eq!(words, expected);
        }
    }
}

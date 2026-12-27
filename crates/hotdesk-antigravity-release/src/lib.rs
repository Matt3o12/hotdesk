//! Installs what Google has published as the newest Antigravity.
//!
//! Google signs nothing. A description of the newest version has the address of an archive and its checksum, so this
//! trusts the server with the description, and the certificates of the connection. Only the newest version can be found,
//! because the address contains a number that nobody else knows. Nothing of the program runs on the host.
//!
//! See <https://antigravity.google/cli/install.sh>, which does the same.

#[cfg(test)]
mod integration;
mod manifest;
mod unpack;

use std::{
    env::consts::ARCH,
    ffi::OsString,
    fs::{self, File},
    io,
    path::{Path, PathBuf},
    time::Duration,
};

use anyhow::{Context, Result, bail, ensure};
use hotdesk_archive::Size;
use hotdesk_download::{Programs, Progress};
use hotdesk_release::{Channel, Releases, Version, Wanted};
use sha2::{Digest, Sha512};

use crate::manifest::Newest;

/// Where Google describes the newest version
pub const SERVER: &str = "https://antigravity-cli-auto-updater-974169037036.us-central1.run.app";

/// Where Google keeps the archives. A description cannot name another place.
const DOWNLOADS: &str = "https://storage.googleapis.com/antigravity-public/";

/// Starts the program in the VM.
const START: &str = include_str!("agy.sh");

/// The description has a few hundred bytes.
const MAX_TEXT: u64 = 1 << 20;
const MAX_TEXT_TIME: Duration = Duration::from_secs(60);

/// The archive is far smaller. More is a mistake, or somebody wants to fill the disk.
const MAX_PACKED: u64 = 1 << 30;

/// Even a slow connection is done then.
const MAX_TIME: Duration = Duration::from_hours(3);

/// The place where versions come from
#[derive(Debug, Clone)]
pub struct Vendor<T = Programs> {
    /// Usually [`SERVER`]. Any other one also has to have the archives.
    pub server: String,
    pub tools: T,
}

/// What the programs on the host do for this
pub trait Tools {
    fn text(&self, url: &str, stopped: &dyn Fn() -> bool) -> Result<Vec<u8>>;
    /// Fails if there are more than `limit` bytes.
    fn fetch(&self, url: &str, target: &Path, limit: u64, progress: Progress) -> Result<()>;
    /// Where the programs are
    fn paths(&self) -> [&Path; 2];
}

/// Reads what the user has written as the version.
pub fn parse(text: &str) -> Result<Wanted> {
    ensure!(
        text == Channel::Latest.name(),
        "'{text}' is not possible for Antigravity, only \"latest\", because Google does not offer any other version. To \
         stay with one, use package with a package from Nix"
    );
    Ok(Wanted::Channel(Channel::Latest))
}

impl Vendor {
    /// Nothing if these are not from [`Releases::arguments`].
    pub fn from_arguments(arguments: Vec<OsString>) -> Option<Self> {
        let [server, curl, zstd] = <[_; 3]>::try_from(arguments).ok()?;
        Some(Self {
            server: server.into_string().ok()?,
            tools: Programs {
                curl: curl.into(),
                zstd: zstd.into(),
            },
        })
    }
}

impl<T: Tools> Releases for Vendor<T> {
    fn source(&self) -> &'static str {
        "antigravity"
    }

    fn newest(&self, channel: Channel, stopped: &dyn Fn() -> bool) -> Result<Version> {
        ensure!(
            channel == Channel::Latest,
            "there is no channel '{}' for Antigravity",
            channel.name()
        );
        Ok(self.description(stopped)?.version)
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
        let packed = self.packed(version, folder, started, progress)?;
        unpack::program(File::open(&packed)?, |length, content| {
            create_disk(length, content, target, mke2fs, progress.stopped)
        })
        .with_context(|| format!("cannot install Antigravity {version}"))?;
        fs::remove_file(&packed)?;
        Ok(())
    }

    fn arguments(&self) -> Vec<OsString> {
        let mut arguments = vec![self.server.clone().into()];
        arguments.extend(self.tools.paths().map(Into::into));
        arguments
    }
}

impl<T: Tools> Vendor<T> {
    fn description(&self, stopped: &dyn Fn() -> bool) -> Result<Newest> {
        let platform = match ARCH {
            // VMs have the processor of the host.
            "aarch64" => "linux_arm64",
            "x86_64" => "linux_amd64",
            other => bail!("there is no Antigravity for {other}"),
        };
        let url = format!("{}/manifests/{platform}.json", self.server);
        let downloads = if self.server == SERVER {
            DOWNLOADS.to_owned()
        } else {
            format!("{}/", self.server)
        };
        manifest::read(&self.tools.text(&url, stopped)?, &downloads)
            .with_context(|| format!("cannot use {url}"))
    }

    /// Puts the archive with this version into the folder, after its checksum was checked.
    fn packed(
        &self,
        version: &Version,
        folder: &Path,
        started: &dyn Fn(Option<u64>),
        progress: Progress,
    ) -> Result<PathBuf> {
        let newest = self.description(progress.stopped)?;
        ensure!(
            newest.version == *version,
            "Google has just published version {} instead of {version}. Please try again",
            newest.version
        );
        started(None);
        let packed = folder.join("packed");
        let url = &newest.url;
        self.tools.fetch(url, &packed, MAX_PACKED, progress)?;
        let mut hash = Sha512::new();
        io::copy(&mut File::open(&packed)?, &mut hash)?;
        ensure!(
            format!("{:x}", hash.finalize()) == newest.checksum,
            "{url} is damaged: it does not have the checksum that Google has published"
        );
        Ok(packed)
    }
}

impl Tools for Programs {
    fn text(&self, url: &str, stopped: &dyn Fn() -> bool) -> Result<Vec<u8>> {
        self.fetch_text(url, MAX_TEXT, MAX_TEXT_TIME, stopped)
    }

    fn fetch(&self, url: &str, target: &Path, limit: u64, progress: Progress) -> Result<()> {
        Programs::fetch(self, url, target, limit, MAX_TIME, progress)
    }

    fn paths(&self) -> [&Path; 2] {
        [&self.curl, &self.zstd]
    }
}

fn create_disk(
    length: u64,
    content: &mut dyn io::Read,
    target: &Path,
    mke2fs: &Path,
    stopped: &dyn Fn() -> bool,
) -> Result<()> {
    let start = START.len() as u64;
    let mut size = Size::default();
    for bytes in [1, start, length] {
        size.add_file(bytes);
    }
    hotdesk_archive::create_disk(target, size, mke2fs, stopped, |archive| {
        archive.folder("bin")?;
        archive.file("bin/agy", true, start, START.as_bytes())?;
        archive.file("agy", true, length, content)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        cell::{Cell, RefCell},
        collections::BTreeMap,
    };

    const PROGRESS: Progress = Progress {
        done: &|_| {},
        stopped: &|| false,
    };

    /// A server with a small archive, which is not unpacked here
    #[derive(Default)]
    struct Site {
        files: BTreeMap<String, String>,
        requests: RefCell<Vec<String>>,
        limit: Cell<u64>,
    }

    impl Tools for Site {
        fn text(&self, url: &str, _: &dyn Fn() -> bool) -> Result<Vec<u8>> {
            self.requests.borrow_mut().push(url.to_owned());
            let file = self.files.get(url).context("no such file")?;
            Ok(file.clone().into())
        }

        fn fetch(&self, url: &str, target: &Path, limit: u64, progress: Progress) -> Result<()> {
            self.limit.set(limit);
            Ok(fs::write(target, self.text(url, progress.stopped)?)?)
        }

        fn paths(&self) -> [&Path; 2] {
            ["/curl", "/zstd"].map(Path::new)
        }
    }

    fn vendor(server: &str, archive: &str) -> Vendor<Site> {
        let checksum = format!("{:x}", Sha512::digest("archive"));
        let manifest =
            format!(r#"{{"version": "1.0.0", "url": "{archive}", "sha512": "{checksum}"}}"#);
        let mut files = BTreeMap::from([(archive.to_owned(), "archive".to_owned())]);
        for platform in ["linux_arm64", "linux_amd64"] {
            let url = format!("{server}/manifests/{platform}.json");
            files.insert(url, manifest.clone());
        }
        Vendor {
            server: server.to_owned(),
            tools: Site {
                files,
                ..Site::default()
            },
        }
    }

    fn packed(vendor: &Vendor<Site>, version: &str) -> Result<String> {
        let folder = tempfile::tempdir().unwrap();
        let version = Version::parse(version).unwrap();
        let packed = vendor.packed(&version, folder.path(), &|_| {}, PROGRESS)?;
        Ok(fs::read_to_string(packed)?)
    }

    const ARCHIVE: &str = "https://storage.googleapis.com/antigravity-public/a/cli.tar.gz";

    #[test]
    fn the_newest_version_is_fetched_and_checked() {
        let vendor = vendor(SERVER, ARCHIVE);
        let newest = vendor.newest(Channel::Latest, &|| false).unwrap();
        assert_eq!(newest.as_str(), "1.0.0");
        assert_eq!(packed(&vendor, "1.0.0").unwrap(), "archive");
        assert_eq!(vendor.tools.limit.get(), 1 << 30);
        assert!(vendor.newest(Channel::Stable, &|| false).is_err());
    }

    #[test]
    fn nothing_that_is_wrong_is_used() {
        let mut damaged = vendor(SERVER, ARCHIVE);
        damaged.tools.files.insert(ARCHIVE.into(), "Archive".into());
        let error = packed(&damaged, "1.0.0").unwrap_err().to_string();
        assert!(error.contains("is damaged"), "{error}");
        let error = packed(&vendor(SERVER, ARCHIVE), "0.9.0").unwrap_err();
        assert!(error.to_string().contains("try again"), "{error}");
    }

    /// Only a server that the user has chosen instead of Google's can have the archives itself.
    #[test]
    fn an_archive_only_comes_from_where_it_belongs() {
        for (server, archive, is_accepted) in [
            (SERVER, ARCHIVE, true),
            (
                SERVER,
                "http://storage.googleapis.com/antigravity-public/a",
                false,
            ),
            (SERVER, "https://storage.googleapis.com/other/a", false),
            (SERVER, "https://example.com/antigravity-public/a", false),
            ("http://127.0.0.1:1", "http://127.0.0.1:1/a", true),
            ("http://127.0.0.1:1", "http://127.0.0.1:12/a", false),
            ("http://127.0.0.1:1", ARCHIVE, false),
        ] {
            let vendor = vendor(server, archive);
            assert_eq!(packed(&vendor, "1.0.0").is_ok(), is_accepted, "{archive}");
            let requests = vendor.tools.requests.borrow();
            assert_eq!(requests.iter().any(|url| url == archive), is_accepted);
        }
    }

    #[test]
    fn only_the_newest_version_can_be_chosen() {
        assert_eq!(parse("latest").unwrap(), Wanted::Channel(Channel::Latest));
        for text in ["stable", "1.6.4", "", "Latest"] {
            let error = parse(text).unwrap_err().to_string();
            assert!(error.contains("only \"latest\"") && error.contains("package"));
        }
    }

    #[test]
    fn another_process_finds_the_same_place() {
        let vendor = Vendor {
            server: "https://site".into(),
            tools: Programs {
                curl: "/curl".into(),
                zstd: "/zstd".into(),
            },
        };
        let same = Vendor::from_arguments(vendor.arguments()).unwrap();
        assert_eq!(format!("{same:?}"), format!("{vendor:?}"));
        assert!(Vendor::from_arguments(vec!["https://site".into()]).is_none());
    }

    #[test]
    fn the_script_finds_the_program() {
        assert!(START.contains(&format!("exec {}/agy ", hotdesk_agents::FOLDER)));
        assert!(START.contains("AGY_CLI_DISABLE_AUTO_UPDATE=true"));
    }
}

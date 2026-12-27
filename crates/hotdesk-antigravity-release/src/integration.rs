//! Runs `mke2fs` and `debugfs`, on files in a temporary folder.

use std::{fs, path::Path, process::Command};

use anyhow::Result;
use flate2::{Compression, write::GzEncoder};
use hotdesk_download::Progress;
use hotdesk_release::{Channel, Releases};
use sha2::{Digest, Sha512};
use tar::{Builder, Header};

use crate::{Tools, Vendor};

/// A server with this archive as the newest version
struct Site(Vec<u8>);

impl Tools for Site {
    fn text(&self, _: &str, _: &dyn Fn() -> bool) -> Result<Vec<u8>> {
        let checksum = format!("{:x}", Sha512::digest(&self.0));
        Ok(
            format!(r#"{{"version": "1.0.0", "url": "https://site/a", "sha512": "{checksum}"}}"#)
                .into(),
        )
    }

    fn fetch(&self, _: &str, target: &Path, _: u64, _: Progress) -> Result<()> {
        Ok(fs::write(target, &self.0)?)
    }

    fn paths(&self) -> [&Path; 2] {
        ["/curl", "/zstd"].map(Path::new)
    }
}

fn archive(names: &[&str]) -> Result<Vec<u8>> {
    let mut builder = Builder::new(GzEncoder::new(Vec::new(), Compression::fast()));
    for name in names {
        let mut header = Header::new_gnu();
        header.set_size(7);
        builder.append_data(&mut header, name, &b"program"[..])?;
    }
    Ok(builder.into_inner()?.finish()?)
}

fn install(names: &[&str], disk: &Path) -> Result<()> {
    let vendor = Vendor {
        server: "https://site".into(),
        tools: Site(archive(names)?),
    };
    let version = vendor.newest(Channel::Latest, &|| false)?;
    let progress = Progress {
        done: &|_| {},
        stopped: &|| false,
    };
    vendor.create_disk(&version, disk, Path::new("mke2fs"), &|_| {}, progress)
}

#[test]
fn the_disk_has_the_program_and_what_starts_it() {
    let folder = tempfile::tempdir().unwrap();
    let disk = folder.path().join("disk");
    install(&["antigravity"], &disk).unwrap();
    let debugfs = |command: &str| {
        let mut debugfs = Command::new("debugfs");
        let output = debugfs.args(["-R", command]).arg(&disk).output().unwrap();
        String::from_utf8_lossy(&output.stdout).into_owned()
    };
    assert_eq!(debugfs("cat /agy"), "program");
    assert!(debugfs("cat /bin/agy").starts_with("#!/bin/sh"));
    for program in ["/agy", "/bin/agy"] {
        assert!(debugfs(&format!("stat {program}")).contains("Mode:  0555"));
    }
    // Nothing else is left next to it.
    assert_eq!(fs::read_dir(folder.path()).unwrap().count(), 1);

    let error = install(&["antigravity", "b"], &folder.path().join("b")).unwrap_err();
    assert!(format!("{error:#}").contains("more than the program"));
}

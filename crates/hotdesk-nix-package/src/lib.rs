//! Gives VMs a package from the Nix store of the host.
//!
//! The VM gets a disk with the package and what it depends on, and sees nothing else of the store. The host's Nix says
//! what that is. Nothing in the package runs on the host.

mod program;

use std::{
    io,
    path::{Component, Path, PathBuf},
    process::{Command, Stdio},
};

use anyhow::{Context, Result, ensure};
use hotdesk_archive::Size;
use hotdesk_rules::line;

pub use program::check;

const STORE: &str = "/nix/store";

/// Where Nix usually is if it is not in `PATH`: for all users, on NixOS, and for a single user
const PROFILES: &[&str] = &[
    "/nix/var/nix/profiles/default",
    "/run/current-system/sw",
    "/nix/var/nix/profiles/per-user/root/profile",
];

/// Nix in the VM keeps what this link leads to.
const ROOT: &str = "/nix/var/nix/gcroots/hotdesk-agent";

const SHOW: &str = include_str!("show-package.sh");

/// Fails unless this can be the path of a package. Does not look at the store.
pub fn check_path(path: &Path) -> Result<()> {
    let name = path.strip_prefix(STORE).ok().and_then(|rest| {
        let mut parts = rest.components();
        match (parts.next(), parts.next()) {
            (Some(Component::Normal(name)), None) => name.to_str(),
            _ => None,
        }
    });
    let is_hash = |hash: &str| {
        let is_valid = |c: char| c.is_ascii_lowercase() || c.is_ascii_digit();
        hash.len() == 32 && hash.chars().all(is_valid)
    };
    let is_plain = |c: char| c.is_ascii_alphanumeric() || "+-._?=".contains(c);
    let is_valid = name
        .and_then(|name| name.split_once('-'))
        .is_some_and(|(hash, name)| {
            is_hash(hash) && !name.is_empty() && name.chars().all(is_plain)
        });
    ensure!(
        is_valid,
        "{} is not a package in the Nix store. Its path looks like {STORE}/…-name-1.0",
        path.display()
    );
    Ok(())
}

/// Creates a disk with the package and everything that it depends on at `target`.
pub fn create_disk(
    package: &Path,
    target: &Path,
    mke2fs: &Path,
    stopped: &dyn Fn() -> bool,
) -> Result<()> {
    let paths = closure(package)?;
    let registration = nix_store(Command::new("nix-store").arg("--dump-db").args(&paths))?;
    let mut size = Size::default();
    size.add_file(registration.len() as u64);
    size.add_file(0);
    for path in &paths {
        size.add_tree(path)?;
    }
    hotdesk_archive::create_disk(target, size, mke2fs, stopped, |archive| {
        let length = registration.len() as u64;
        archive.file("registration", false, length, registration.as_slice())?;
        archive.folder("store")?;
        for path in &paths {
            archive.tree(path, &Path::new("store").join(path.strip_prefix(STORE)?))?;
        }
        Ok(())
    })
}

/// A part of the setup script for a VM that has the disk in `folder`, which has to be the one that
/// `hotdesk-package.service` in the image knows.
pub fn script(package: &Path, folder: &str) -> String {
    let show = line("show_package", &[folder]);
    // Without a root, cleaning up the store in the VM would fail.
    let root = line("ln -sfn --", &[&package.to_string_lossy(), ROOT]);
    [SHOW, &show, &root].concat()
}

/// The package and everything that it depends on
fn closure(package: &Path) -> Result<Vec<PathBuf>> {
    let mut command = Command::new("nix-store");
    let output = nix_store(command.args(["--query", "--requisites"]).arg(package))?;
    let text = String::from_utf8(output).context("Nix names a path that is not text")?;
    let paths: Vec<_> = text.lines().map(PathBuf::from).collect();
    for path in &paths {
        check_path(path)?;
    }
    ensure!(
        paths.iter().any(|path| path == package),
        "Nix does not know {}",
        package.display()
    );
    Ok(paths)
}

/// Runs a `nix-store` of the host, the first one that exists. Returns what it prints.
fn nix_store(command: &mut Command) -> Result<Vec<u8>> {
    let output = match command.stdin(Stdio::null()).output() {
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            let mut places = PROFILES
                .iter()
                .map(|profile| Path::new(profile).join("bin/nix-store"));
            let place = places
                .find(|place| place.exists())
                .context("cannot find the program nix-store, which knows what a package needs")?;
            Command::new(place)
                .args(command.get_args())
                .stdin(Stdio::null())
                .output()
        }
        output => output,
    }
    .context("cannot run nix-store")?;
    ensure!(
        output.status.success(),
        "nix-store failed: {}",
        String::from_utf8_lossy(&output.stderr).trim()
    );
    Ok(output.stdout)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_packages_in_the_store_are_accepted() {
        let hash = "hfr1j2g006zvm86pzycvbvfwddw72k8w";
        check_path(Path::new(&format!("/nix/store/{hash}-claude-code-2.1.355"))).unwrap();
        for path in [
            "claude".to_owned(),
            "/usr".to_owned(),
            "/nix/store".to_owned(),
            format!("/nix/store/{hash}"),
            format!("/nix/store/{hash}-"),
            format!("/nix/store/{hash}-a/bin/a"),
            format!("/nix/store/{hash}-a/.."),
            format!("/nix/store/../store/{hash}-a"),
            format!("/nix/store/{hash}-it's"),
            format!("/nix/store/{hash}-a b"),
            "/nix/store/short-a".to_owned(),
            format!("/home/me/{hash}-a"),
        ] {
            let error = check_path(Path::new(&path)).unwrap_err().to_string();
            assert!(error.contains("is not a package"), "{path}: {error}");
        }
    }
}

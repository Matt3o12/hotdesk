//! Stores each prepared dev shell on a disk of its own, and shows it to VMs.
//!
//!   store/         its packages, as they are in /nix/store
//!   registration   what Nix has to know about them. The package that needs all others comes last
//!   environment    its variables and its hook, as a script for Bash
//!
//! The VM that writes the disk has run a flake that an agent may have changed, so anything can be on it. The host never
//! looks at its content. A session shows it, but only adds what its own system does not have: in `/nix/store`, whatever
//! comes from the image counts, see `show-shell.sh`, and Nix does not learn anything new about it from the disk, see
//! `register-dev-shell` in the image.

use std::{path::Path, time::Duration};

use anyhow::Result;
use hotdesk_disk_mount::{NEW, READ_ONLY};
use hotdesk_prepared::{Entry, Store};
use hotdesk_rules::{File, Rule};
use hotdesk_ssh::quote;

/// How a VM recognises the disk
pub const SERIAL: &str = "hotdesk-dev-shell";

/// The same for the one that it has to write
pub const NEW_SERIAL: &str = "hotdesk-new-shell";

/// Where the disk is in the VM. The image knows this path as well.
const FOLDER: &str = "/opt/hotdesk/dev-shell";

/// Where the VM has to write a new one
const NEW_FOLDER: &str = "/run/hotdesk/new-dev-shell";

/// The script for that. It gets the profile of Nix with the shell, and the file with its environment.
pub const WRITE: &str = "/run/hotdesk/write-dev-shell";

/// Makes the new disk complete. It runs as root once everything is on it.
pub const FINISH: &str = include_str!("finish.sh");

/// The same as for the disk of a VM, from which everything is copied. It only uses space for what is written.
const SIZE: u64 = 64 << 30;

/// Change this when an earlier version of hotdesk could not use a disk or its description any more, or the other way
/// round. All shells are prepared again then.
const VERSION: u32 = 2;

/// How long a shell stays without being used: the version of it that was used last, and older ones
const NEWEST_UNUSED: Duration = Duration::from_hours(90 * 24);
const OLDER_UNUSED: Duration = Duration::from_hours(7 * 24);

/// Of all shells of a project together. Branches and worktrees can need different ones.
const MAX_OLDER: usize = 4;

/// Where the disks are in this folder
pub fn store(cache: &Path) -> Store {
    Store {
        folder: cache.join("dev-shells"),
        version: VERSION,
        info: "info.json",
        disk: "shell.img",
        origin: "source.json",
    }
}

/// Deletes what nobody needs any more. Sessions that run are not affected. `shell` gets the description of a disk, and
/// returns the same for all versions of a shell.
pub fn clean<T: PartialEq>(cache: &Path, shell: &dyn Fn(&[u8]) -> T) -> Result<()> {
    hotdesk_prepared::clean(&store(cache), &|entries| outdated(entries, shell))
}

fn outdated<'a, T: PartialEq>(entries: &'a [Entry], shell: &dyn Fn(&[u8]) -> T) -> Vec<&'a Entry> {
    let mut shells = Vec::new();
    let mut older = 0;
    let is_outdated = |entry: &&Entry| {
        let shell = shell(&entry.info);
        if !shells.contains(&shell) {
            shells.push(shell);
            return entry.unused() > NEWEST_UNUSED;
        }
        older += 1;
        older > MAX_OLDER || entry.unused() > OLDER_UNUSED
    };
    entries.iter().filter(is_outdated).collect()
}

/// Creates an empty disk for a new shell.
pub fn create(target: &Path, mke2fs: &Path) -> Result<()> {
    hotdesk_disk::create(target, SIZE, mke2fs)
}

/// Shows the disk with [`SERIAL`], so that its packages are in the Nix store of the VM. If it is damaged, the user reads
/// that `deletion` is the command to get rid of it.
pub fn show(deletion: &str) -> Rule {
    let mount = hotdesk_disk_mount::script(SERIAL, FOLDER, READ_ONLY);
    let show = include_str!("show-shell.sh");
    let deletion = quote(deletion.as_ref());
    let deletion = deletion.to_string_lossy();
    Rule::Script(format!("{mount}{show}show_shell {FOLDER} {deletion}\n"))
}

/// What a VM needs that has to write the disk with [`NEW_SERIAL`]
pub fn write() -> [Rule; 2] {
    let mount = hotdesk_disk_mount::script(NEW_SERIAL, NEW_FOLDER, NEW);
    [
        Rule::Script(mount),
        Rule::File(File::new(WRITE, include_str!("write-shell.sh"))),
    ]
}

#[cfg(test)]
mod integration {
    use super::*;
    use std::process::Command;

    #[test]
    fn a_damaged_shell_names_the_way_out() {
        let Rule::Script(script) = show("delete 'a b' $HOME") else {
            panic!("not a script")
        };
        // Without the mount, the folder is missing.
        let (_, script) = script.split_once("\nshow_shell()").unwrap();
        let script = format!("show_shell(){script}");
        let output = Command::new("sh").args(["-c", &script]).output().unwrap();
        assert_eq!(output.status.code(), Some(1));
        let message = String::from_utf8(output.stderr).unwrap();
        assert!(message.ends_with(": delete 'a b' $HOME\n"), "{message}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hotdesk_prepared::Prepared;
    use hotdesk_stored::Owner;
    use std::time::SystemTime;

    #[test]
    fn the_newest_version_of_each_shell_stays_longer() {
        let cache = tempfile::tempdir().unwrap();
        let prepared =
            Prepared::open(&store(cache.path()), &Owner::Project("/project".into())).unwrap();
        let save = |info: &str, days: u64| {
            let lock = prepared.lock(&|| {}, &|| false).unwrap();
            let entry = lock.save(None, info.as_bytes()).unwrap();
            let time = SystemTime::now() - Duration::from_hours(24 * days);
            entry.set_used(time).unwrap();
        };
        // The first letter stands for the shell.
        for (info, days) in [
            ("a1", 80),
            ("a2", 81),
            ("b1", 0),
            ("b2", 1),
            ("b3", 2),
            ("b4", 3),
            ("c1", 4),
            ("c2", 5),
            ("c3", 6),
            ("d1", 91),
            ("e1", 10),
            ("e2", 11),
        ] {
            save(info, days);
        }
        clean(cache.path(), &|info| info.first().copied()).unwrap();
        let left = prepared.entries().unwrap().into_iter();
        let left: Vec<_> = left
            .map(|entry| String::from_utf8(entry.info).unwrap())
            .collect();
        assert_eq!(left, ["b1", "b2", "b3", "b4", "c1", "c2", "e1", "a1"]);
    }
}

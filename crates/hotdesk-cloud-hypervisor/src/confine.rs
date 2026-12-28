//! Keeps the program that shares a folder inside of it.
//!
//! virtiofsd looks up files safely, but uses the names in other requests as they are. Root in the VM can send such
//! requests past its own kernel, for example to rename `../.bashrc`. That is why Linux itself refuses everything
//! outside of the folder here.

use std::{fs::File, os::fd::AsFd};

use anyhow::{Result, anyhow};
use landlock::{
    ABI, Access, AccessFs, BitFlags, CompatLevel, Compatible, PathBeneath, Ruleset, RulesetAttr,
    RulesetCreated, RulesetCreatedAttr, path_beneath_rules,
};

/// The first version that also covers changing the size of files.
const VERSION: ABI = ABI::V3;

/// Programs and their libraries. Every user can read them.
const PROGRAMS: [&str; 4] = ["/nix/store", "/usr", "/lib", "/lib64"];

/// Fails if Linux cannot do this. Changes nothing.
pub fn check() -> Result<()> {
    new_ruleset().map(|_| ())
}

/// From now on, this process and those that it starts can only use the folder, and run programs of the system.
pub fn confine(folder: &File, writable: bool) -> Result<()> {
    let read = AccessFs::ReadFile | AccessFs::ReadDir;
    let access = if writable {
        read | AccessFs::from_write(VERSION)
    } else {
        read
    };
    new_ruleset()?
        .add_rules(path_beneath_rules(PROGRAMS, AccessFs::from_read(VERSION)))?
        // What virtiofsd wants to know about itself. Linux keeps the secrets of other processes out of reach.
        .add_rules(path_beneath_rules(["/proc"], read))?
        .add_rule(PathBeneath::new(folder.as_fd(), access))?
        .restrict_self()?;
    Ok(())
}

fn new_ruleset() -> Result<RulesetCreated> {
    let everything: BitFlags<AccessFs> = AccessFs::from_all(VERSION);
    Ruleset::default()
        // Without this, it would do as much as the kernel can, which may be nothing.
        .set_compatibility(CompatLevel::HardRequirement)
        .handle_access(everything)
        .and_then(Ruleset::create)
        // The error only lists the rights by their names in the kernel.
        .map_err(|_| {
            anyhow!(
                "this computer cannot share folders with a VM safely. That needs Linux 6.2 or newer, with Landlock \
                 turned on"
            )
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        fs,
        io::{self, ErrorKind},
        thread,
    };

    /// Whether a process that Landlock confines can move files between folders here if its rules allow everything.
    ///
    /// It cannot if something around it uses Landlock, too, and has not allowed this, even if that has no rules for files at
    /// all. The sandbox of Nix is like that, depending on its version. No rules of ours can change it.
    fn can_move_between_folders() -> bool {
        let root = tempfile::tempdir().unwrap();
        let path = |name: &str| root.path().join(name);
        fs::create_dir(path("sub")).unwrap();
        fs::write(path("file"), "").unwrap();
        let folder = File::open(root.path()).unwrap();
        let everything = AccessFs::from_all(VERSION);
        let moved = thread::scope(|scope| {
            let moving = scope.spawn(|| {
                let rules = new_ruleset().unwrap();
                let rules = rules.add_rule(PathBeneath::new(folder.as_fd(), everything));
                rules.unwrap().restrict_self().unwrap();
                fs::rename(path("file"), path("sub/file"))
            });
            moving.join().unwrap()
        });
        match moved {
            Ok(()) => true,
            Err(error) if error.kind() == ErrorKind::CrossesDevices => false,
            Err(error) => panic!("{error}"),
        }
    }

    #[test]
    fn nothing_outside_of_the_folder_can_be_used() {
        let moved = if can_move_between_folders() {
            None
        } else {
            Some(ErrorKind::CrossesDevices)
        };
        for (writable, expected) in [
            (true, [None, moved, None, None]),
            (false, [Some(ErrorKind::PermissionDenied); 4]),
        ] {
            let root = tempfile::tempdir().unwrap();
            let path = |name: &str| root.path().join(name);
            fs::create_dir_all(path("shared/sub")).unwrap();
            for file in ["secret", "shared/file", "shared/other"] {
                fs::write(path(file), "content").unwrap();
            }
            let folder = File::open(path("shared")).unwrap();
            // It applies to a single thread and those that it starts, so the other tests go on as usual.
            let results = thread::scope(|scope| {
                scope
                    .spawn(|| {
                        confine(&folder, writable).unwrap();
                        let outside = [
                            fs::read(path("secret")).map(|_| ()),
                            fs::write(path("secret"), "changed"),
                            fs::remove_file(path("secret")),
                            fs::create_dir(path("new")),
                            fs::rename(path("secret"), path("shared/stolen")),
                            fs::rename(path("shared/other"), path("secret")),
                            fs::hard_link(path("shared/other"), path("link")),
                        ];
                        for (position, result) in outside.into_iter().enumerate() {
                            let kind = result.expect_err(&format!("{position}")).kind();
                            assert_eq!(kind, ErrorKind::PermissionDenied, "{position}");
                        }
                        assert_eq!(fs::read(path("shared/file")).unwrap(), b"content");
                        [
                            fs::write(path("shared/file"), "changed"),
                            fs::rename(path("shared/file"), path("shared/sub/file")),
                            fs::create_dir(path("shared/new")),
                            fs::remove_file(path("shared/other")),
                        ]
                    })
                    .join()
                    .unwrap()
            });
            let kinds = results
                .each_ref()
                .map(|result| result.as_ref().err().map(io::Error::kind));
            assert_eq!(kinds, expected, "{results:?}");
            assert_eq!(fs::read(path("secret")).unwrap(), b"content");
        }
    }
}

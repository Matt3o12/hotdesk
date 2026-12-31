//! Which folders no VM may see, whatever the user wants.

use std::path::{Path, PathBuf};

use anyhow::{Result, ensure};
use hotdesk_rules::HOME;

use crate::links::{is_second_path, real};

/// Folders that belong to the system in the VM, or to that of the host. On macOS, `/System` also
/// contains a second path to every file.
pub const SYSTEM: &[&str] = &[
    "/Applications",
    "/Library",
    "/System",
    "/bin",
    "/boot",
    "/dev",
    "/etc",
    "/lib",
    "/nix",
    "/private/etc",
    "/private/var",
    "/proc",
    "/root",
    "/run",
    "/sbin",
    "/sys",
    "/tmp",
    "/usr",
    "/var",
];

/// Exceptions, where macOS keeps temporary files.
const TEMPORARY: &[&str] = &["/private/var/folders", "/private/var/tmp"];

/// What no VM may see.
#[derive(Debug, Clone)]
pub struct Limits {
    system: &'static [&'static str],
    pub home: PathBuf,
    own: Vec<PathBuf>,
}

impl Limits {
    pub fn new(system: &'static [&'static str], home: &Path, own: &[&Path]) -> Self {
        Self {
            system,
            home: real(home),
            own: own.iter().map(|folder| real(folder)).collect(),
        }
    }

    /// Fails for hotdesk's own folders, and everything in them or around them.
    pub fn check_own(&self, path: &Path) -> Result<()> {
        for own in &self.own {
            ensure!(
                !own.starts_with(path) && !path.starts_with(own),
                "{} cannot be used in a VM, because hotdesk keeps its own data in {}",
                path.display(),
                own.display()
            );
        }
        Ok(())
    }

    pub fn check(&self, folder: &Path) -> Result<()> {
        let name = folder.display();
        ensure!(
            !self.home.starts_with(folder),
            "{name} contains the whole home folder, with passwords and keys. Choose a folder in it"
        );
        self.check_own(folder)?;
        ensure!(
            !is_second_path(folder),
            "{name} cannot be used in a VM. Use the usual path of this folder"
        );
        // A folder in it does not get in the way, and the user of a Linux host can have the same home folder.
        // That is so if the host itself is one of hotdesk's VMs.
        ensure!(
            !Path::new(HOME).starts_with(folder),
            "{name} cannot be used in a VM, because {HOME} belongs to the system"
        );
        let is_temporary = TEMPORARY
            .iter()
            .any(|parent| folder.starts_with(parent) && folder != Path::new(parent));
        for system in self.system.iter().map(Path::new) {
            ensure!(
                is_temporary || (!system.starts_with(folder) && !folder.starts_with(system)),
                "{name} cannot be used in a VM, because {} belongs to the system",
                system.display()
            );
        }
        Ok(())
    }
}

/// Fails if no VM on any computer may see this folder. Looks at nothing, so this is only certain for some folders.
/// `home` stands for the home folder.
pub fn check_anywhere(folder: &Path, home: &Path) -> Result<()> {
    // Could be a link to a folder that is possible. On macOS, /tmp itself is one.
    let may_be_link = |system: &&str| folder != Path::new(system) && folder.starts_with(system);
    if folder == Path::new("/tmp") || SYSTEM.iter().any(may_be_link) {
        return Ok(());
    }
    let limits = Limits {
        system: SYSTEM,
        home: home.to_owned(),
        own: Vec::new(),
    };
    limits.check(folder)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, os::unix::fs::symlink};

    #[test]
    fn a_folder_that_does_not_exist_can_be_checked() {
        let folder = tempfile::tempdir().unwrap();
        let root = fs::canonicalize(folder.path()).unwrap();
        fs::create_dir(root.join("home")).unwrap();
        symlink("home", root.join("link")).unwrap();
        let home = root.join("home");
        let limits = Limits {
            system: &[],
            home: home.clone(),
            own: vec![root.join("cache")],
        };
        let missing = real(&root.join("link/a/b"));
        assert_eq!(missing, home.join("a/b"));
        assert!(limits.check(&missing).is_ok());
        assert!(limits.check(&real(&root.join("link"))).is_err());
    }

    #[test]
    fn folders_of_the_system_are_never_shared() {
        let limits = Limits {
            system: SYSTEM,
            home: "/Users/me".into(),
            own: vec!["/Users/me/.cache/hotdesk".into()],
        };
        for folder in [
            "/",
            "/Users",
            "/usr/share",
            "/home",
            "/home/agent",
            "/private",
            "/private/etc/ssh",
            "/private/var/db",
            "/private/var/folders",
            "/Library/Fonts",
            "/nix",
            "/System/Volumes/Data/Users/me/a",
            "/.nofollow/Users/me",
            "/.vol/1/2",
        ] {
            assert!(limits.check(Path::new(folder)).is_err(), "{folder}");
        }
        for folder in [
            "/Users/me/a",
            "/Users/other",
            "/private/tmp/a",
            "/private/var/folders/ab/cd/T/a",
            "/Users/me/Library/a",
            "/Volumes/a",
            "/opt/a",
            "/home/agent/a",
            "/home/me/a",
        ] {
            assert!(limits.check(Path::new(folder)).is_ok(), "{folder}");
        }
    }
}

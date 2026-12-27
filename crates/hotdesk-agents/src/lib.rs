//! Keeps installed agents on the host, and shows them to VMs.
//!
//! Each version is a disk of its own, which is written once and before any VM gets it. A session only gets a clone, so
//! it can neither change what later ones start with nor be disturbed if a version is deleted.
//!
//! This does not know where an agent comes from or what is on its disk.

use std::{
    path::{Path, PathBuf},
    time::Duration,
};

use anyhow::{Context, Result};
use hotdesk_prepared::{Entry, Keep, Prepared};
use hotdesk_rules::Rule;

/// How the VM recognises the disk. The platform has to pass this on as its serial number.
pub const SERIAL: &str = "hotdesk-agent";

/// Where the disk is in the VM
pub const FOLDER: &str = "/opt/hotdesk/agent";

const MOUNT: &str = include_str!("mount-agent.sh");

/// The last version that somebody has used always stays, because there may be no internet when it is needed again.
const KEEP: Keep = Keep {
    at_least: 1,
    // Whoever has chosen some versions needs all of them, however many there are.
    at_most: usize::MAX,
    unused: Duration::from_hours(30 * 24),
};

/// Change this when disks are written differently.
const FORMAT: u32 = 1;

/// How the caller takes part in work that can last for minutes
pub struct Progress<'a> {
    /// Called if another hotdesk installs something from the same source at the moment
    pub waiting: &'a dyn Fn(),
    /// Work ends with an error soon after this returns true.
    pub stopped: &'a dyn Fn() -> bool,
}

/// The installed agents that come from one source. Different sources never wait for each other.
#[derive(Debug)]
pub struct Installed(Prepared);

impl Installed {
    /// `all` is the folder for the agents of all sources.
    pub fn open(all: &Path, source: &str) -> Result<Self> {
        Prepared::open(all, Path::new(source)).map(Self)
    }

    /// The disk with exactly this agent, if it is installed. `id` has to stand for everything that decides about the
    /// content.
    pub fn find(&self, id: &str) -> Result<Option<PathBuf>> {
        let entries = self.0.entries()?.into_iter();
        let mut fitting = entries.filter(|entry| entry.info == info(id));
        // One that was just deleted by somebody else does not count.
        Ok(fitting
            .find(|entry| entry.disk().is_some() && entry.touch().is_ok())
            .and_then(|entry: Entry| entry.disk()))
    }

    /// The same, but calls `create` with the place for the disk if it is not installed. If two need the same at
    /// once, only one of them does the work.
    pub fn find_or_create(
        &self,
        id: &str,
        progress: &Progress,
        create: impl FnOnce(&Path) -> Result<()>,
    ) -> Result<PathBuf> {
        if let Some(disk) = self.find(id)? {
            return Ok(disk);
        }
        let lock = self.0.lock(progress.waiting, progress.stopped)?;
        if let Some(disk) = self.find(id)? {
            return Ok(disk);
        }
        let disk = lock.work()?.join("disk");
        create(&disk)?;
        let entry = lock.save(Some(&disk), &info(id))?;
        entry
            .disk()
            .context("the installed agent was deleted. Please try again")
    }
}

fn info(id: &str) -> Vec<u8> {
    format!("{FORMAT} {id}").into()
}

/// Deletes what nobody needs any more. Sessions that run are not affected.
pub fn clean(all: &Path) -> Result<()> {
    hotdesk_prepared::clean(all, &KEEP, &|_| false)
}

/// Shows the disk in the VM, and makes `program` available for everyone. That is a name and its place in the VM.
/// `script` is what else has to happen before the program can run.
pub fn rule((name, place): (&str, &Path), script: &str) -> Rule {
    let place = place.display();
    // The place never contains special characters, because hotdesk has checked where it comes from.
    Rule::Script(format!(
        "{MOUNT}mount_agent {FOLDER}\n{script}ln -sfn -- '{place}' '/usr/local/bin/{name}'\n"
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use anyhow::bail;
    use std::fs;

    const PROGRESS: Progress = Progress {
        waiting: &|| {},
        stopped: &|| false,
    };

    #[test]
    fn an_agent_is_only_installed_once() {
        let all = tempfile::tempdir().unwrap();
        let installed = Installed::open(all.path(), "a").unwrap();
        assert_eq!(installed.find("1").unwrap(), None);
        let create = |content: &'static str| {
            move |disk: &Path| {
                fs::write(disk, content)?;
                Ok(())
            }
        };
        let disk = installed
            .find_or_create("1", &PROGRESS, create("one"))
            .unwrap();
        assert_eq!(fs::read(&disk).unwrap(), b"one");
        let again = installed
            .find_or_create("1", &PROGRESS, |_| bail!("again"))
            .unwrap();
        assert_eq!(again, disk);
        assert_eq!(installed.find("1").unwrap(), Some(disk));
        assert_eq!(installed.find("2").unwrap(), None);
        let other = Installed::open(all.path(), "b").unwrap();
        assert_eq!(other.find("1").unwrap(), None);
    }

    #[test]
    fn a_failure_leaves_nothing() {
        let all = tempfile::tempdir().unwrap();
        let installed = Installed::open(all.path(), "a").unwrap();
        let result = installed.find_or_create("1", &PROGRESS, |disk| {
            fs::write(disk, "half")?;
            bail!("the connection was lost")
        });
        assert!(result.is_err());
        assert_eq!(installed.find("1").unwrap(), None);
        let folder = fs::read_dir(all.path()).unwrap().next().unwrap().unwrap();
        let left = fs::read_dir(folder.path()).unwrap();
        let left: Vec<_> = left.map(|entry| entry.unwrap().file_name()).collect();
        assert_eq!(left, ["lock"]);
    }
}

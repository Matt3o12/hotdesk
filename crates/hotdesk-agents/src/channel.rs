use std::{
    fs,
    io::ErrorKind,
    path::{Path, PathBuf},
    process,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use anyhow::{Context, Result};

use crate::{FORGOTTEN, UNUSED};

/// How long the newest version counts as such
const FRESH: Duration = Duration::from_hours(24);

/// After a failure, for example without internet
const RETRY: Duration = Duration::from_hours(1);

/// The start of the name of a file that is not complete
const NEW: &str = ".";

/// Remembers which version is the newest one, so that a session does not have to ask anybody.
///
/// This is a small file next to the installed agents, which only the host sees. An exact version can have one as well,
/// which only says why it could not be installed.
#[derive(Debug)]
pub struct Channel {
    file: PathBuf,
}

/// What is known about a channel
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Checked {
    /// The newest version at that time. It was installed.
    pub version: Option<String>,
    /// Why there is no newer answer
    pub error: Option<String>,
    /// In seconds since 1970
    next: u64,
}

impl Channel {
    /// `all` is the same folder as for [`crate::Installed`]. The name has to be one for a file.
    pub fn new(all: &Path, name: &str) -> Self {
        Self {
            file: all.join(name),
        }
    }

    /// Something that nobody can read is like nothing, because it is easy to find out again.
    pub fn read(&self) -> Checked {
        let text = fs::read_to_string(&self.file).unwrap_or_default();
        let mut lines = text.lines();
        let mut next = || lines.next().filter(|line| !line.is_empty());
        Checked {
            next: next().and_then(|line| line.parse().ok()).unwrap_or(0),
            version: next().map(str::to_owned),
            error: next().map(str::to_owned),
        }
    }

    /// Remembers that somebody looks for a new version now. If nobody hears of it again, others only try the same
    /// after a while.
    pub fn begin(&self) -> Result<()> {
        self.write(self.read().version.as_deref(), RETRY, None)
    }

    pub fn succeed(&self, version: &str) -> Result<()> {
        self.write(Some(version), FRESH, None)
    }

    /// There is nothing to remember about it.
    pub fn forget(&self) -> Result<()> {
        match fs::remove_file(&self.file) {
            Err(error) if error.kind() != ErrorKind::NotFound => {
                Err(error).with_context(|| format!("cannot delete {}", self.file.display()))
            }
            _ => Ok(()),
        }
    }

    /// The version stays the same.
    pub fn fail(&self, error: &str) -> Result<()> {
        self.write(self.read().version.as_deref(), RETRY, Some(error))
    }

    fn write(&self, version: Option<&str>, wait: Duration, error: Option<&str>) -> Result<()> {
        let next = seconds(SystemTime::now()) + wait.as_secs();
        let line = |text: Option<&str>| text.unwrap_or_default().replace('\n', " ");
        let text = format!("{next}\n{}\n{}\n", line(version), line(error));
        // Others see the old content or the new one.
        let name = self.file.file_name().unwrap_or_default().display();
        let new = format!("{NEW}{name}.{}", process::id());
        let new = self.file.with_file_name(new);
        fs::write(&new, text)
            .and_then(|()| fs::rename(&new, &self.file))
            .with_context(|| format!("cannot write {}", self.file.display()))
    }
}

impl Checked {
    /// Whether it is time to look for a new version
    pub fn is_due(&self) -> bool {
        self.is_due_at(seconds(SystemTime::now()))
    }

    fn is_due_at(&self, now: u64) -> bool {
        // If it is further away, somebody has changed the clock.
        now >= self.next || self.next > now + FRESH.as_secs()
    }
}

/// The versions that the channels name
pub fn newest(all: &Path) -> Result<Vec<String>> {
    let files = files(all)?.into_iter().filter(|file| !file.is_new);
    Ok(files
        .filter_map(|file| file.channel.read().version)
        .collect())
}

/// Deletes files that nobody needs any more.
pub fn clean(all: &Path) -> Result<()> {
    for File {
        channel,
        is_new,
        age,
    } in files(all)?
    {
        let limit = if is_new { FORGOTTEN } else { UNUSED };
        if age > limit && (is_new || channel.read().version.is_none()) {
            channel.forget()?;
        }
    }
    Ok(())
}

struct File {
    channel: Channel,
    /// Whether somebody has not finished it
    is_new: bool,
    age: Duration,
}

fn files(all: &Path) -> Result<Vec<File>> {
    let entries = match fs::read_dir(all) {
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
        entries => entries?,
    };
    let mut files = Vec::new();
    for entry in entries {
        let entry = entry?;
        // Somebody may just have replaced it.
        let Ok(metadata) = entry.metadata() else {
            continue;
        };
        if !metadata.is_file() {
            continue;
        }
        let name = entry.file_name();
        files.push(File {
            is_new: name.as_encoded_bytes().starts_with(NEW.as_bytes()),
            age: metadata.modified()?.elapsed().unwrap_or_default(),
            channel: Channel { file: entry.path() },
        });
    }
    Ok(files)
}

fn seconds(time: SystemTime) -> u64 {
    time.duration_since(UNIX_EPOCH)
        .map_or(0, |time| time.as_secs())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_failure_keeps_the_version() {
        let folder = tempfile::tempdir().unwrap();
        let channel = Channel::new(folder.path(), "latest");
        assert_eq!(channel.read(), Checked::default());
        assert!(channel.read().is_due());
        channel.begin().unwrap();
        assert!(!channel.read().is_due());
        assert_eq!(channel.read().version, None);
        channel.succeed("1").unwrap();
        channel.fail("no\ninternet").unwrap();
        let found = channel.read();
        assert_eq!(found.version.as_deref(), Some("1"));
        assert_eq!(found.error.as_deref(), Some("no internet"));
        assert_eq!(fs::read_dir(folder.path()).unwrap().count(), 1);
    }

    #[test]
    fn it_is_due_once_a_day() {
        let folder = tempfile::tempdir().unwrap();
        let channel = Channel::new(folder.path(), "latest");
        let now = seconds(SystemTime::now());
        let hour = 3600;
        channel.succeed("1").unwrap();
        let found = channel.read();
        assert!(!found.is_due_at(now + 23 * hour));
        assert!(found.is_due_at(now + 25 * hour));
        // The clock was wrong when it was written.
        assert!(found.is_due_at(now - 2 * hour));
        channel.fail("x").unwrap();
        assert!(!channel.read().is_due_at(now + hour / 2));
        assert!(channel.read().is_due_at(now + 2 * hour));
    }

    #[test]
    fn a_damaged_file_does_not_matter() {
        let folder = tempfile::tempdir().unwrap();
        let channel = Channel::new(folder.path(), "latest");
        for content in ["", "x", "\n\n\n", "99999999999999999999999\n"] {
            fs::write(folder.path().join("latest"), content).unwrap();
            assert_eq!(channel.read(), Checked::default(), "{content}");
        }
    }

    #[test]
    fn what_was_left_behind_is_deleted() {
        let folder = tempfile::tempdir().unwrap();
        let missing = folder.path().join("missing");
        clean(&missing).unwrap();
        assert_eq!(newest(&missing).unwrap(), [""; 0]);
        Channel::new(folder.path(), "latest").succeed("1").unwrap();
        Channel::new(folder.path(), "2.0.0").fail("gone").unwrap();
        fs::write(folder.path().join(".latest.123"), "5\n3\n\n").unwrap();
        let count = || fs::read_dir(folder.path()).unwrap().count();
        clean(folder.path()).unwrap();
        assert_eq!(newest(folder.path()).unwrap(), ["1"]);
        assert_eq!(count(), 3);
        for (age, left) in [(2 * FORGOTTEN, 2), (2 * UNUSED, 1)] {
            for file in fs::read_dir(folder.path()).unwrap() {
                let file = fs::File::open(file.unwrap().path()).unwrap();
                file.set_modified(SystemTime::now() - age).unwrap();
            }
            clean(folder.path()).unwrap();
            assert_eq!(newest(folder.path()).unwrap(), ["1"]);
            assert_eq!(count(), left);
        }
    }
}

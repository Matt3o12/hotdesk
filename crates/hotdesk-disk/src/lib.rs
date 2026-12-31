//! Prepares system disks and hands out copy-on-write clones.
//!
//! The image that hotdesk ships is small and lives in the Nix store. That is another volume, so
//! it cannot be cloned from there. It is copied to the cache folder once and enlarged. This
//! template is never written to again. Its clones do not depend on it, so it can be deleted
//! while VMs are running.
//!
//! On macOS, the file system clones files. On Linux, the disk of a VM is a file with only the changes, see
//! `overlay.rs`. Only the VM's process understands it, until [`finish`] has made a plain image of it.

#[cfg(test)]
mod integration;
#[cfg(target_os = "linux")]
mod overlay;

use std::{
    fs::{self, File, FileTimes, TryLockError},
    hash::{DefaultHasher, Hash, Hasher},
    io::{self, ErrorKind, Read, Write},
    os::unix::fs::{DirBuilderExt, FileExt, MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
    process::Command,
    thread::sleep,
    time::{Duration, Instant, SystemTime},
};

use anyhow::{Context, Result, ensure};
use rustix::fs::statvfs;

/// Templates of other versions are deleted when nobody used them for this long. The current one always stays, because each
/// update of the system starts from it.
const KEEP_UNUSED: Duration = Duration::from_hours(48);

/// The user is told if waiting for somebody else takes longer.
const NOTICEABLE: Duration = Duration::from_secs(1);

const LOCK: &str = "lock";

/// Change this when templates are prepared differently.
const FORMAT: u32 = 1;

/// How to turn an image into a disk.
#[derive(Debug)]
pub struct Template<'a> {
    /// Folder for the templates. Clones have to be on the same volume.
    pub folder: PathBuf,
    /// An ext4 file system without partitions.
    pub image: PathBuf,
    /// Size of the disk in bytes. It only uses space for what is written.
    pub size: u64,
    pub resize2fs: &'a Path,
}

/// A template that exists
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Stored {
    file: PathBuf,
    /// What it takes on the host, in bytes
    pub space: u64,
    /// When a VM has started with it for the last time
    pub used: SystemTime,
    /// Whether the next VM of this hotdesk needs it, or nobody can say that
    pub is_current: bool,
}

/// How the caller takes part in work that can last for seconds.
pub struct Progress<'a> {
    /// Called when a template has to be prepared first.
    pub preparing: &'a dyn Fn(),
    /// Called once if somebody else does that, and it takes longer.
    pub waiting: &'a dyn Fn(),
    /// Work ends with an error soon after this returns true.
    pub stopped: &'a dyn Fn() -> bool,
}

/// Makes a file system as large as its disk.
type Enlarge<'a> = dyn Fn(&Path) -> Result<()> + 'a;

impl Progress<'_> {
    fn check(&self) -> Result<()> {
        ensure!(!(self.stopped)(), "interrupted");
        Ok(())
    }
}

impl Template<'_> {
    /// Creates a new disk at `target`.
    pub fn clone_to(&self, target: &Path, progress: &Progress) -> Result<()> {
        self.clone_with(&|disk| enlarge(disk, self.resize2fs), target, progress)
    }

    fn clone_with(&self, enlarge: &Enlarge, target: &Path, progress: &Progress) -> Result<()> {
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&self.folder)
            .with_context(|| format!("cannot create {}", self.folder.display()))?;
        let template = self.path()?;

        loop {
            {
                // As long as someone holds this lock, no template is deleted.
                let _lock = self.lock(File::try_lock_shared, progress)?;
                match File::open(&template) {
                    Ok(file) => {
                        // Remember when it was last used.
                        file.set_times(FileTimes::new().set_modified(SystemTime::now()))?;
                        return clone(&template, target);
                    }
                    Err(error) if error.kind() == ErrorKind::NotFound => {}
                    Err(error) => {
                        return Err(error)
                            .with_context(|| format!("cannot open {}", template.display()));
                    }
                }
            }

            let _lock = self.lock(File::try_lock, progress)?;
            // Someone else may have prepared it in the meantime.
            if !template.exists() {
                self.remove_old()?;
                (progress.preparing)();
                self.prepare(enlarge, &template, progress)
                    .context("cannot prepare the VM's disk")?;
            }
        }
    }

    /// All templates, also those of other versions of hotdesk
    pub fn stored(&self) -> Result<Vec<Stored>> {
        let entries = match fs::read_dir(&self.folder) {
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
            entries => entries.with_context(|| format!("cannot read {}", self.folder.display()))?,
        };
        let current = self.path().ok();
        let mut stored = Vec::new();
        for entry in entries {
            let file = entry?.path();
            // Somebody else may be deleting it.
            if file.extension().is_some_and(|extension| extension == "img")
                && let Ok(metadata) = file.metadata()
            {
                stored.push(Stored {
                    space: metadata.blocks() * 512,
                    used: metadata.modified()?,
                    is_current: current.as_ref().is_none_or(|current| *current == file),
                    file,
                });
            }
        }
        Ok(stored)
    }

    /// Deletes these templates, except for those that somebody has used in the meantime. Running VMs do not need them.
    /// Returns how much they took, in bytes.
    pub fn delete(&self, wanted: &[Stored]) -> Result<u64> {
        if wanted.is_empty() {
            return Ok(0);
        }
        let progress = Progress {
            preparing: &|| {},
            waiting: &|| {},
            stopped: &|| false,
        };
        let _lock = self.lock(File::try_lock, &progress)?;
        let stored = self.stored()?.into_iter();
        let mut space = 0;
        for stored in stored.filter(|stored| wanted.contains(stored)) {
            remove(&stored.file)?;
            space += stored.space;
        }
        Ok(space)
    }

    /// Deletes those that nobody has used for a while. If another hotdesk is busy with them, the next start does that.
    pub fn clean(&self) -> Result<()> {
        if !self.folder.exists() {
            return Ok(());
        }
        match self.open_lock()?.try_lock() {
            Ok(()) => self.remove_old(),
            Err(TryLockError::WouldBlock) => Ok(()),
            Err(TryLockError::Error(error)) => Err(error.into()),
        }
    }

    /// Stands for everything that decides about the content.
    fn id(&self) -> Result<String> {
        let image = self
            .image
            .canonicalize()
            .with_context(|| format!("cannot find the image {}", self.image.display()))?;
        let metadata = image.metadata()?;
        let mut hasher = DefaultHasher::new();
        FORMAT.hash(&mut hasher);
        self.size.hash(&mut hasher);
        image.hash(&mut hasher);
        metadata.len().hash(&mut hasher);
        metadata.modified()?.hash(&mut hasher);
        metadata.ino().hash(&mut hasher);
        Ok(format!("{:016x}", hasher.finish()))
    }

    fn path(&self) -> Result<PathBuf> {
        Ok(self.folder.join(self.id()?).with_extension("img"))
    }

    /// Waits for the lock, but not when the user wants to stop.
    fn lock(
        &self,
        try_lock: fn(&File) -> Result<(), TryLockError>,
        progress: &Progress,
    ) -> Result<File> {
        let file = self.open_lock()?;
        let start = Instant::now();
        let mut is_mentioned = false;
        loop {
            match try_lock(&file) {
                Ok(()) => return Ok(file),
                Err(TryLockError::WouldBlock) => {
                    progress.check()?;
                    if !is_mentioned && start.elapsed() > NOTICEABLE {
                        is_mentioned = true;
                        (progress.waiting)();
                    }
                    sleep(Duration::from_millis(20));
                }
                Err(TryLockError::Error(error)) => {
                    return Err(error)
                        .with_context(|| format!("cannot lock {}", self.folder.display()));
                }
            }
        }
    }

    fn open_lock(&self) -> Result<File> {
        let path = self.folder.join(LOCK);
        File::options()
            .create(true)
            .truncate(false)
            .write(true)
            .open(&path)
            .with_context(|| format!("cannot open {}", path.display()))
    }

    /// Only for the holder of the exclusive lock.
    fn prepare(&self, enlarge: &Enlarge, template: &Path, progress: &Progress) -> Result<()> {
        // Nobody else writes at the same time, so the name does not have to be unique. If
        // this fails, the next attempt removes the file.
        let temporary = template.with_extension("tmp");
        let result = self.write(enlarge, &temporary, progress);
        if result.is_err() {
            let _ = fs::remove_file(&temporary);
            // An interrupted program is not the reason for the failure.
            progress.check()?;
        }
        result?;
        fs::rename(&temporary, template)?;
        Ok(())
    }

    fn write(&self, enlarge: &Enlarge, path: &Path, progress: &Progress) -> Result<()> {
        let mut from = File::open(&self.image)
            .with_context(|| format!("cannot open {}", self.image.display()))?;
        let mut to = File::options()
            .create_new(true)
            .write(true)
            .mode(0o600)
            .open(path)?;

        let mut buffer = vec![0; 8 << 20];
        loop {
            progress.check()?;
            let length = from.read(&mut buffer)?;
            let Some(data) = buffer.get(..length).filter(|data| !data.is_empty()) else {
                break;
            };
            to.write_all(data)?;
        }
        ensure!(
            to.metadata()?.len() <= self.size,
            "the image is larger than the disk"
        );
        to.set_len(self.size)?;

        enlarge(path)?;
        // After a power failure, there must not be a finished name with half the content.
        to.sync_all()?;
        Ok(())
    }

    /// Only for the holder of the exclusive lock.
    fn remove_old(&self) -> Result<()> {
        for entry in fs::read_dir(&self.folder)? {
            let path = entry?.path();
            if path.extension().is_some_and(|extension| extension == "tmp") {
                remove(&path)?;
            }
        }
        let is_old = |stored: &Stored| {
            let unused = stored.used.elapsed();
            !stored.is_current && unused.is_ok_and(|time| time > KEEP_UNUSED)
        };
        for stored in self.stored()?.iter().filter(|stored| is_old(stored)) {
            remove(&stored.file)?;
        }
        Ok(())
    }
}

fn remove(file: &Path) -> Result<()> {
    fs::remove_file(file).with_context(|| format!("cannot delete {}", file.display()))
}

fn enlarge(disk: &Path, resize2fs: &Path) -> Result<()> {
    let output = Command::new(resize2fs)
        // Otherwise it writes a gigabyte of zeros. The kernel does not need them.
        .env("RESIZE2FS_FORCE_LAZY_ITABLE_INIT", "1")
        .arg(disk)
        .output()
        .with_context(|| format!("cannot run {}", resize2fs.display()))?;
    ensure!(
        output.status.success(),
        "resize2fs failed: {}",
        String::from_utf8_lossy(&output.stderr).trim()
    );
    Ok(())
}

/// How much more fits on the volume with this folder, in bytes, for the user
pub fn free_space(folder: &Path) -> io::Result<u64> {
    let stat = statvfs(folder)?;
    Ok(stat.f_bavail * stat.f_frsize)
}

/// Creates an empty disk for data, for a VM. It only uses space for what is written, and cannot grow later.
///
/// Its file system has no journal, because a disk that was in use during a crash is thrown away. That is also
/// what [`is_clean`] relies on.
pub fn create(target: &Path, size: u64, mke2fs: &Path) -> Result<()> {
    // The part that never changes
    #[cfg(target_os = "linux")]
    let image = &overlay::base(target);
    #[cfg(not(target_os = "linux"))]
    let image = target;
    let create = || {
        File::options()
            .create_new(true)
            .write(true)
            .mode(0o600)
            .open(image)?
            .set_len(size)?;
        let output = Command::new(mke2fs)
            // The user may have a configuration of their own.
            .env_remove("MKE2FS_CONFIG")
            .args(["-q", "-F", "-t", "ext4"])
            // Nobody else needs the blocks that are usually reserved for root.
            .args(["-m", "0"])
            .args(["-O", "^has_journal,^resize_inode"])
            // Otherwise it writes gigabytes of zeros.
            .args(["-E", "lazy_itable_init=1,nodiscard,root_owner=0:0"])
            .arg(image)
            .output()
            .with_context(|| format!("cannot run {}", mke2fs.display()))?;
        ensure!(
            output.status.success(),
            "mke2fs failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        );
        #[cfg(target_os = "linux")]
        overlay::create(target)?;
        Ok(())
    };
    create().with_context(|| format!("cannot create {}", target.display()))
}

/// Creates a copy for a VM that does not use space until the VM changes something. The original has to be a
/// plain image, and nobody may write to it.
pub fn clone(disk: &Path, target: &Path) -> Result<()> {
    #[cfg(target_os = "linux")]
    let result = overlay::clone(disk, target);
    // Clones the file on APFS.
    #[cfg(not(target_os = "linux"))]
    let result = fs::copy(disk, target);
    result.with_context(|| format!("cannot create {}", target.display()))?;
    Ok(())
}

/// Turns the disk of a VM that has stopped into a plain image, which can be kept and read. On Linux, this
/// copies the content if the file system cannot clone it.
#[cfg_attr(
    not(target_os = "linux"),
    allow(clippy::unnecessary_wraps, reason = "it can fail on Linux")
)]
pub fn finish(disk: &Path) -> Result<()> {
    #[cfg(target_os = "linux")]
    overlay::finish(disk).with_context(|| format!("cannot finish {}", disk.display()))?;
    #[cfg(not(target_os = "linux"))]
    let _ = disk;
    Ok(())
}

/// Whether a plain image can be kept for later VMs: it still starts like a disk of hotdesk, and its file system was
/// unmounted properly and without errors. Without a journal, it could be damaged otherwise.
///
/// Apple's framework cannot be told that an image is plain. It looks for the mark of another format in the first bytes,
/// and a VM can write one there. With `shdw`, the next VM would get what the VM describes instead of the file's content,
/// and could make the file larger than the disk. With `encrcdsa`, macOS would ask the user for a password. File systems of
/// ext4 leave these bytes empty, so anything in them is refused, whatever it means.
pub fn is_clean(disk: &Path) -> Result<bool> {
    // The superblock comes after them.
    const UNUSED: usize = 1024;
    // In the superblock: a fixed number, followed by the state
    const PLACE: usize = UNUSED + 56;
    const EXT4: [u8; 2] = [0x53, 0xef];
    const CLEAN: [u8; 2] = [1, 0];
    let mut found = [0; PLACE + 4];
    File::open(disk)?.read_exact_at(&mut found, 0)?;
    Ok(found.starts_with(&[0; UNUSED]) && found.ends_with(&[EXT4, CLEAN].concat()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use anyhow::bail;
    use std::{
        sync::atomic::{AtomicUsize, Ordering},
        thread,
    };

    struct Setup {
        root: tempfile::TempDir,
    }

    fn setup() -> Setup {
        let root = tempfile::tempdir().unwrap();
        fs::write(root.path().join("image"), "content").unwrap();
        Setup { root }
    }

    /// Takes a moment, so that others have to wait.
    const SLOWLY: &Enlarge = &|_| {
        sleep(Duration::from_millis(100));
        Ok(())
    };

    impl Setup {
        fn template(&self) -> Template<'_> {
            Template {
                folder: self.root.path().join("templates"),
                image: self.root.path().join("image"),
                size: 1 << 20,
                resize2fs: Path::new("/missing/resize2fs"),
            }
        }

        fn files(&self) -> Vec<String> {
            let mut names: Vec<_> = fs::read_dir(self.root.path().join("templates"))
                .unwrap()
                .map(|entry| entry.unwrap().file_name().into_string().unwrap())
                .collect();
            names.sort();
            names
        }
    }

    const QUIET: Progress = Progress {
        preparing: &|| {},
        waiting: &|| {},
        stopped: &|| false,
    };

    #[test]
    fn concurrent_starts_prepare_the_template_once() {
        let setup = setup();
        let prepared = AtomicUsize::new(0);
        thread::scope(|scope| {
            for i in 0..8 {
                let (setup, prepared) = (&setup, &prepared);
                scope.spawn(move || {
                    let progress = Progress {
                        preparing: &|| {
                            prepared.fetch_add(1, Ordering::Relaxed);
                        },
                        waiting: &|| {},
                        stopped: &|| false,
                    };
                    let target = setup.root.path().join(format!("disk{i}"));
                    let template = setup.template();
                    template.clone_with(SLOWLY, &target, &progress).unwrap();
                    finish(&target).unwrap();
                    let disk = fs::read(target).unwrap();
                    assert_eq!(disk.len(), 1 << 20);
                    assert!(disk.starts_with(b"content\0"));
                });
            }
        });
        assert_eq!(prepared.into_inner(), 1);
    }

    #[test]
    fn failures_leave_no_template() {
        let setup = setup();
        let target = setup.root.path().join("disk");
        let fail = |_: &Path| bail!("broken");
        let error = setup.template().clone_with(&fail, &target, &QUIET);
        let error = error.unwrap_err();
        assert!(format!("{error:#}").contains("broken"));
        assert_eq!(setup.files(), ["lock"]);
        assert!(!target.exists());
    }

    #[test]
    fn a_disk_is_only_clean_after_an_unmount() {
        let folder = tempfile::tempdir().unwrap();
        let disk = folder.path().join("disk");
        let mut content = vec![0; 4096];
        for (state, is_clean) in [(1, true), (0, false), (2, false), (3, false)] {
            content.splice(1080..1084, [0x53, 0xef, state, 0]);
            fs::write(&disk, &content).unwrap();
            assert_eq!(super::is_clean(&disk).unwrap(), is_clean, "{state}");
        }
        fs::write(&disk, vec![0; 4096]).unwrap();
        assert!(!super::is_clean(&disk).unwrap());
    }

    #[test]
    fn a_disk_that_claims_another_format_is_not_clean() {
        let folder = tempfile::tempdir().unwrap();
        let disk = folder.path().join("disk");
        let mut content = vec![0; 4096];
        content.splice(1080..1084, [0x53, 0xef, 1, 0]);
        for (place, mark) in [(0, "shdw"), (0, "encrcdsa"), (1023, "x")] {
            let mut content = content.clone();
            content.splice(place..place + mark.len(), mark.bytes());
            fs::write(&disk, content).unwrap();
            assert!(!super::is_clean(&disk).unwrap(), "{mark}");
        }
    }

    #[test]
    fn says_that_somebody_else_prepares_the_template() {
        let setup = setup();
        let template = setup.template();
        fs::create_dir_all(&template.folder).unwrap();
        let other = File::create(template.folder.join("lock")).unwrap();
        other.lock().unwrap();
        // The other one never finishes, so this only ends because of the message.
        let is_told = std::cell::Cell::new(false);
        let progress = Progress {
            preparing: &|| {},
            waiting: &|| is_told.set(true),
            stopped: &|| is_told.get(),
        };
        let target = setup.root.path().join("disk");
        assert!(template.clone_to(&target, &progress).is_err());
        assert!(!target.exists());
    }

    #[test]
    fn stops_when_asked() {
        let setup = setup();
        let progress = Progress {
            preparing: &|| {},
            waiting: &|| {},
            stopped: &|| true,
        };
        let target = setup.root.path().join("disk");
        let template = setup.template();
        assert!(template.clone_with(SLOWLY, &target, &progress).is_err());
        assert_eq!(setup.files(), ["lock"]);
    }

    #[test]
    fn only_unused_templates_are_deleted() {
        let setup = setup();
        let template = setup.template();
        template
            .clone_with(SLOWLY, &setup.root.path().join("disk"), &QUIET)
            .unwrap();
        let recent = template.path().unwrap();

        let old = template.folder.join("old.img");
        let file = File::create(&old).unwrap();
        file.set_modified(SystemTime::now() - 2 * KEEP_UNUSED)
            .unwrap();
        fs::write(template.folder.join("crashed.tmp"), "").unwrap();

        // A new version of the image
        fs::write(&template.image, "new content").unwrap();
        template
            .clone_with(SLOWLY, &setup.root.path().join("disk2"), &QUIET)
            .unwrap();
        assert!(recent.exists());
        assert!(!old.exists());
        assert_eq!(setup.files().len(), 3);
    }

    #[test]
    fn old_templates_can_be_deleted_at_any_time() {
        let setup = setup();
        let template = setup.template();
        template.clean().unwrap();
        assert_eq!(template.stored().unwrap(), []);
        let target = setup.root.path().join("disk");
        template.clone_with(SLOWLY, &target, &QUIET).unwrap();
        let current = template.path().unwrap();
        for (name, days) in [("old.img", 3), ("newer.img", 1)] {
            let file = File::create(template.folder.join(name)).unwrap();
            let time = SystemTime::now() - Duration::from_hours(24 * days);
            file.set_modified(time).unwrap();
        }
        // The next VM needs this one, however old it is.
        let file = File::open(&current).unwrap();
        file.set_modified(SystemTime::now() - 9 * KEEP_UNUSED)
            .unwrap();
        {
            // Somebody may be about to use one.
            let other = File::open(template.folder.join(LOCK)).unwrap();
            other.lock_shared().unwrap();
            template.clean().unwrap();
            assert!(template.folder.join("old.img").exists());
        }
        // It does nothing if a program that another test has just started still has the lock.
        for _ in 0..500 {
            template.clean().unwrap();
            if !template.folder.join("old.img").exists() {
                break;
            }
            sleep(Duration::from_millis(10));
        }
        let mut stored = template.stored().unwrap();
        stored.sort_by_key(|stored| stored.is_current);
        let found: Vec<_> = stored
            .iter()
            .map(|stored| (&stored.file, stored.is_current))
            .collect();
        let newer = template.folder.join("newer.img");
        assert_eq!(found, [(&newer, false), (&current, true)]);

        // Somebody uses it at the last moment.
        File::open(&newer)
            .unwrap()
            .set_modified(SystemTime::now())
            .unwrap();
        template.delete(&stored[..1]).unwrap();
        assert!(newer.exists());
        let stored = template.stored().unwrap();
        let old: Vec<_> = stored
            .into_iter()
            .filter(|stored| !stored.is_current)
            .collect();
        template.delete(&old).unwrap();
        assert_eq!(setup.files().len(), 2);
    }
}

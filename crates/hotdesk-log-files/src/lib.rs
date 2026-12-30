//! The files with hotdesk's log: their names, and what they contain.
//!
//! Only the user can read them, and no VM can see them. All times are in UTC.
//!
//!   <start>-<name>.log       for a session, such as `2026-12-30T14-05-12-review.log`
//!   background-<day>.log     for everything else, such as `background-2026-12-30.log`
//!
//! Each line has a time, a level, the ID of a process, and a message. The first line of a session names its project, so that
//! the project can be found again.

use std::{
    fs::{self, DirBuilder, File, OpenOptions},
    io::{BufRead, BufReader, ErrorKind, Read, Write},
    os::unix::fs::{DirBuilderExt, OpenOptionsExt},
    path::{Path, PathBuf},
    process,
    time::{Duration, SystemTime},
};

use anyhow::{Context, Result};
use hotdesk_notice::printable;
use humantime::{format_rfc3339_millis, format_rfc3339_seconds, parse_rfc3339};

/// How long a file stays after its last message
const KEPT: Duration = Duration::from_hours(7 * 24);

const BACKGROUND: &str = "background-";
const END: &str = ".log";

/// As in `2026-12-30T14-05-12`
const START_LENGTH: usize = 19;

/// What comes before the project in the first line
const PROJECT: &str = " hotdesk: the project is ";

/// The first line is never longer. A path has up to 4096 bytes on Linux, and can grow when it is made visible.
const MAX_FIRST: u64 = 64 << 10;

/// Several sessions can start in the same second, but not that many.
const ATTEMPTS: u32 = 100;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LogFile {
    pub path: PathBuf,
    pub kind: Kind,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Kind {
    Session {
        name: String,
        /// As in the name of the file. Later ones are larger.
        start: String,
        /// Made visible, see [`LogFile::is_of`]. Missing if the first line does not say it.
        project: Option<String>,
    },
    /// Everything outside of sessions
    Background,
}

impl LogFile {
    /// Whether it belongs to a session of this project
    pub fn is_of(&self, folder: &Path) -> bool {
        let Kind::Session { project, .. } = &self.kind else {
            return false;
        };
        project.as_ref() == Some(&visible(folder))
    }

    pub fn file_name(&self) -> &str {
        name_of(&self.path)
    }
}

fn visible(folder: &Path) -> String {
    printable(&folder.to_string_lossy())
}

fn name_of(path: &Path) -> &str {
    let name = path.file_name().and_then(|name| name.to_str());
    name.unwrap_or_default()
}

/// A line of the log, with its end. `text` must not contain another one.
pub fn line(level: &str, text: &str) -> String {
    let time = format_rfc3339_millis(SystemTime::now());
    format!("{time} {level:5} {} {text}\n", process::id())
}

/// When this line was written. Nothing if it is damaged.
pub fn time_of(line: &str) -> Option<SystemTime> {
    parse_rfc3339(line.split(' ').next()?).ok()
}

/// The file for everything that belongs to no session at this moment
pub fn background(folder: &Path) -> PathBuf {
    let now = format_rfc3339_seconds(SystemTime::now()).to_string();
    let day = now.split('T').next().unwrap_or_default();
    folder.join(format!("{BACKGROUND}{day}{END}"))
}

/// Opens a file to add lines. Each of them has to be written at once, because others may do the same.
pub fn open(path: &Path) -> Result<File> {
    options().create(true).open(path).with_context(|| {
        // Usually, the folder is there.
        format!("cannot open {}", path.display())
    })
}

/// The same for a file that has to exist
pub fn open_existing(path: &Path) -> Result<File> {
    let file = options().open(path);
    file.with_context(|| format!("cannot open {}", path.display()))
}

fn options() -> OpenOptions {
    let mut options = OpenOptions::new();
    options.append(true).mode(0o600);
    options
}

pub fn create_folder(folder: &Path) -> Result<()> {
    let created = DirBuilder::new().recursive(true).mode(0o700).create(folder);
    created.with_context(|| format!("cannot create {}", folder.display()))
}

/// Creates the file for a session that starts now.
pub fn create(folder: &Path, name: &str, project: &Path) -> Result<(PathBuf, File)> {
    let now = SystemTime::now();
    let mut attempt = 0;
    let (path, mut file) = loop {
        // Another session has the name of this second.
        let start = now + Duration::from_secs(attempt.into());
        let start = format_rfc3339_seconds(start).to_string();
        let start = start.trim_end_matches('Z').replace(':', "-");
        let path = folder.join(format!("{start}-{name}{END}"));
        match options().create_new(true).open(&path) {
            Err(error) if error.kind() == ErrorKind::AlreadyExists && attempt < ATTEMPTS => {
                attempt += 1;
            }
            file => {
                break (
                    path.clone(),
                    file.with_context(|| format!("cannot create {}", path.display()))?,
                );
            }
        }
    };
    let text = format!("{}{}", PROJECT.trim_start(), visible(project));
    file.write_all(line("INFO", &text).as_bytes())?;
    Ok((path, file))
}

/// Gives the file of a session another name for that. Whoever has opened it can go on. Returns the path that it has now,
/// which is still the old one if this is not possible.
pub fn rename(path: PathBuf, name: &str) -> PathBuf {
    let Some((start, _)) = name_of(&path).split_at_checked(START_LENGTH) else {
        return path;
    };
    let new = path.with_file_name(format!("{start}-{name}{END}"));
    // Unlike a plain new name, this never replaces another file.
    if new == path || fs::hard_link(&path, &new).is_err() {
        return path;
    }
    let _ = fs::remove_file(path);
    new
}

/// All files, the oldest one first. There are none without the folder.
pub fn list(folder: &Path) -> Result<Vec<LogFile>> {
    let entries = match fs::read_dir(folder) {
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
        entries => entries.with_context(|| format!("cannot read {}", folder.display()))?,
    };
    let mut files = Vec::new();
    for entry in entries {
        let path = entry?.path();
        if let Some(kind) = kind(&path) {
            files.push(LogFile { path, kind });
        }
    }
    // All names start with the time, except for those of the background.
    files.sort_by(|a, b| a.path.cmp(&b.path));
    Ok(files)
}

/// Nothing if it is no file of the log.
fn kind(path: &Path) -> Option<Kind> {
    let name = name_of(path).strip_suffix(END)?;
    if name.starts_with(BACKGROUND) {
        return Some(Kind::Background);
    }
    let (start, name) = name.split_at_checked(START_LENGTH)?;
    let name = name.strip_prefix('-')?;
    start
        .starts_with(|c: char| c.is_ascii_digit())
        .then(|| Kind::Session {
            name: name.to_owned(),
            start: start.to_owned(),
            project: project(path),
        })
}

fn project(path: &Path) -> Option<String> {
    let mut first = String::new();
    let file = File::open(path).ok()?;
    let mut start = BufReader::new(file.take(MAX_FIRST));
    start.read_line(&mut first).ok()?;
    let (_, project) = first.trim_end_matches('\n').split_once(PROJECT)?;
    Some(project.to_owned())
}

/// Deletes the files that got their last message long ago. `in_use` are the names of those of running sessions.
pub fn clean(folder: &Path, in_use: &[String]) -> Result<()> {
    for file in list(folder)? {
        let is_old = || -> Option<bool> {
            let changed = file.path.metadata().ok()?.modified().ok()?;
            Some(changed.elapsed().ok()? > KEPT)
        };
        if !in_use.iter().any(|name| name == file.file_name()) && is_old() == Some(true) {
            let removed = fs::remove_file(&file.path);
            // Another hotdesk may do the same.
            if let Err(error) = removed
                && error.kind() != ErrorKind::NotFound
            {
                return Err(error)
                    .with_context(|| format!("cannot delete {}", file.path.display()));
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs::FileTimes, os::unix::fs::PermissionsExt};
    use tempfile::{TempDir, tempdir};

    fn folder() -> (TempDir, PathBuf) {
        let root = tempdir().unwrap();
        let folder = root.path().join("state/log");
        create_folder(&folder).unwrap();
        (root, folder)
    }

    #[test]
    fn only_the_user_can_read_them() {
        let (root, folder) = folder();
        let mode = |path: &Path| path.metadata().unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&root.path().join("state")), 0o700);
        assert_eq!(mode(&folder), 0o700);
        let (session, _) = create(&folder, "a", Path::new("/a")).unwrap();
        assert_eq!(mode(&session), 0o600);
        let background = background(&folder);
        open(&background).unwrap();
        assert_eq!(mode(&background), 0o600);
    }

    #[test]
    fn a_session_is_found_by_its_project() {
        let (_root, folder) = folder();
        let project = Path::new("/a\nb/c hotdesk: the project is /d");
        let (path, mut file) = create(&folder, "my-app", project).unwrap();
        writeln!(file, "x hotdesk: the project is /other").unwrap();
        open(&background(&folder)).unwrap();
        fs::write(folder.join("notes.txt"), "").unwrap();
        fs::write(folder.join("ä.log"), "").unwrap();
        let files = list(&folder).unwrap();
        let [session, background] = &files[..] else {
            panic!("{files:?}");
        };
        assert_eq!(session.path, path);
        assert!(matches!(&session.kind, Kind::Session { name, .. } if name == "my-app"));
        assert!(session.is_of(project) && !session.is_of(Path::new("/other")));
        assert_eq!(background.kind, Kind::Background);
        assert!(!background.is_of(project));
        assert_eq!(list(&folder.join("missing")).unwrap(), []);
    }

    #[test]
    fn sessions_of_the_same_second_have_their_own_files() {
        let (_root, folder) = folder();
        let project = Path::new("/a");
        let paths = [(); 3].map(|()| create(&folder, "a", project).unwrap().0);
        assert_eq!(list(&folder).unwrap().len(), 3);
        // The second one gets another name, and a third file is in the way of that.
        let [first, second, third] = paths;
        let renamed = rename(second.clone(), "a-2");
        assert!(name_of(&renamed).ends_with("-a-2.log") && !second.exists());
        assert!(
            list(&folder)
                .unwrap()
                .iter()
                .all(|file| file.is_of(project))
        );
        let in_the_way = rename(first.clone(), "b");
        fs::copy(&in_the_way, &first).unwrap();
        assert_eq!(rename(first.clone(), "b"), first);
        assert_eq!(rename(third.clone(), "a"), third);
    }

    #[test]
    fn lines_have_a_time() {
        let line = line("WARN", "text");
        let words: Vec<_> = line.split_whitespace().collect();
        assert_eq!(words[1..], ["WARN", &process::id().to_string(), "text"]);
        let age = time_of(&line).unwrap().elapsed().unwrap();
        assert!(age < Duration::from_secs(60));
        assert_eq!(time_of("damaged"), None);
    }

    #[test]
    fn old_files_are_deleted() {
        let (_root, folder) = folder();
        let create = |name: &str, days: u64| {
            let path = folder.join(name);
            let old = SystemTime::now() - Duration::from_hours(days * 24 + 1);
            let times = FileTimes::new().set_modified(old);
            File::create(&path).unwrap().set_times(times).unwrap();
        };
        create("2026-01-01T00-00-00-old.log", 7);
        create("2026-01-01T00-00-00-running.log", 30);
        create("2026-01-01T00-00-00-new.log", 6);
        create("background-2026-01-01.log", 7);
        create("notes.txt", 30);
        clean(&folder, &["2026-01-01T00-00-00-running.log".to_owned()]).unwrap();
        let mut left: Vec<_> = fs::read_dir(&folder)
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        left.sort();
        assert_eq!(
            left,
            [
                "2026-01-01T00-00-00-new.log",
                "2026-01-01T00-00-00-running.log",
                "notes.txt"
            ]
        );
    }
}

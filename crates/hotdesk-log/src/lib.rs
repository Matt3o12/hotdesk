//! Writes what hotdesk does to a file: one for each session, and one for each day for everything else.
//!
//! Several processes write to the same file, without waiting for each other. Each of them only adds whole lines at its end.
//! A log that cannot be written never stops anything.

#[cfg(test)]
mod integration;

use std::{
    env,
    fs::File,
    io::Write,
    panic::{set_hook, take_hook},
    path::{Path, PathBuf},
    process::Command,
    sync::{Mutex, OnceLock, PoisonError},
};

use anyhow::{Error, Result};
use hotdesk_events::{Lines, filter, terminal};
use hotdesk_log_files::{background, create, create_folder, line, open, open_existing, rename};
use hotdesk_notice::notice;
use tracing::{Metadata, error, metadata::LevelFilter};
use tracing_subscriber::{Layer, layer::SubscriberExt, registry};

/// What the files get
const FILES: &str = "HOTDESK_LOG";

/// Tells the programs that hotdesk starts in the background where the files are. Not for users.
const FOLDER: &str = "HOTDESK_LOG_FOLDER";

/// What a process writes to a file at most, so that a VM cannot fill the disk.
const MAX_WRITTEN: u64 = 10_000_000;

static LOG: OnceLock<Mutex<Log>> = OnceLock::new();

/// Starts to log. Everything belongs to no session at first. Fails if the user wants something that is not possible.
pub fn start(folder: PathBuf) -> Result<()> {
    let wanted = filter(FILES, "info").map_err(Error::msg)?;
    let terminal = terminal().map_err(Error::msg)?;
    // Then, there are no files either.
    let is_on = wanted.max_level_hint() != Some(LevelFilter::OFF);
    if is_on {
        let _ = LOG.set(Mutex::new(Log::new(folder)));
    }
    let files = Lines(write).with_filter(wanted);
    let subscriber = registry().with(terminal).with(files);
    tracing::subscriber::set_global_default(subscriber)?;
    log_panics();
    Ok(())
}

/// Only where it was. The text can contain anything, so it stays where it always is, in the terminal.
fn log_panics() {
    let usual = take_hook();
    set_hook(Box::new(move |panic| {
        let place = panic.location().map(ToString::to_string);
        error!("a bug in hotdesk, at {}", place.unwrap_or_default());
        usual(panic);
    }));
}

/// The same for a program that got the folder from [`pass_on`]. Without it, nothing is logged.
pub fn start_in_background() -> Result<()> {
    env::var_os(FOLDER).map_or(Ok(()), |folder| start(folder.into()))
}

/// Lets a program that goes on after hotdesk write to the same folder.
pub fn pass_on(command: &mut Command) {
    with(|log| command.env(FOLDER, &log.folder));
}

/// From now on, everything belongs to a session that is about to start. Another one may take the name before that.
pub fn begin_session(name: &str, project: &Path) {
    with(|log| {
        let created = create_folder(&log.folder).and_then(|()| create(&log.folder, name, project));
        match created {
            Ok((path, file)) => log.place = Place::Session(Output::new(path, file)),
            Err(error) => log.fail(&error),
        }
    });
}

/// Says how the session is called in the end. Returns the name of its file, if there is one.
pub fn name_session(name: &str) -> Option<String> {
    with(|log| match &mut log.place {
        Place::Session(output) => {
            output.path = rename(output.path.clone(), name);
            Some(output.path.file_name()?.to_str()?.to_owned())
        }
        Place::Background(_) => None,
    })?
}

/// From now on, everything belongs to a session that runs already. `file` is the name of its file.
pub fn join_session(file: &str) {
    with(|log| {
        let path = log.folder.join(file);
        // Without the file, the messages are still useful in the other one.
        if let Ok(file) = open_existing(&path) {
            log.place = Place::Session(Output::new(path, file));
        }
    });
}

/// Nothing if there are no files.
fn with<T>(act: impl FnOnce(&mut Log) -> T) -> Option<T> {
    let log = LOG.get()?;
    Some(act(&mut log.lock().unwrap_or_else(PoisonError::into_inner)))
}

fn write(metadata: &Metadata, text: &str) {
    let text = format!("{}: {text}", metadata.target());
    with(|log| log.write(&line(metadata.level().as_str(), &text)));
}

struct Log {
    folder: PathBuf,
    place: Place,
    /// The user knows it, and nobody tries it again.
    has_failed: bool,
}

enum Place {
    /// Opened when there is something to write, because most commands have nothing to say
    Background(Option<Output>),
    Session(Output),
}

impl Log {
    fn new(folder: PathBuf) -> Self {
        Self {
            folder,
            place: Place::Background(None),
            has_failed: false,
        }
    }

    fn write(&mut self, line: &str) {
        if !self.has_failed
            && let Err(error) = self.try_to_write(line)
        {
            self.fail(&error);
        }
    }

    fn fail(&mut self, error: &Error) {
        if !self.has_failed {
            notice(format!(
                "cannot write the log: {error:#}. hotdesk goes on without it"
            ));
        }
        self.has_failed = true;
    }

    fn try_to_write(&mut self, line: &str) -> Result<()> {
        let output = match &mut self.place {
            Place::Session(output) => output,
            Place::Background(output) => {
                let path = background(&self.folder);
                match output {
                    Some(output) if output.path == path => output,
                    // The first message, or a new day
                    output => {
                        create_folder(&self.folder)?;
                        let file = open(&path)?;
                        output.insert(Output::new(path, file))
                    }
                }
            }
        };
        output.write(line)
    }
}

struct Output {
    path: PathBuf,
    file: File,
    written: u64,
}

impl Output {
    fn new(path: PathBuf, file: File) -> Self {
        Self {
            path,
            file,
            written: 0,
        }
    }

    fn write(&mut self, text: &str) -> Result<()> {
        if self.written > MAX_WRITTEN {
            return Ok(());
        }
        self.written += text.len() as u64;
        if self.written <= MAX_WRITTEN {
            self.file.write_all(text.as_bytes())?;
        } else {
            let last =
                "hotdesk: this process has written too much, so nothing more of it follows here";
            self.file.write_all(line("WARN", last).as_bytes())?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use tempfile::tempdir;

    fn session(log: &mut Log, name: &str) {
        create_folder(&log.folder).unwrap();
        let (path, file) = create(&log.folder, name, Path::new("/a")).unwrap();
        log.place = Place::Session(Output::new(path, file));
    }

    #[test]
    fn nothing_is_created_before_there_is_a_message() {
        let root = tempdir().unwrap();
        let mut log = Log::new(root.path().join("log"));
        assert!(!log.folder.exists());
        log.write("one\n");
        log.write("two\n");
        let text = fs::read_to_string(background(&log.folder)).unwrap();
        assert_eq!(text, "one\ntwo\n");
        // After midnight
        if let Place::Background(Some(output)) = &mut log.place {
            output.path.set_file_name("background-2026-01-01.log");
        }
        log.write("three\n");
        let text = fs::read_to_string(background(&log.folder)).unwrap();
        assert_eq!(text, "one\ntwo\nthree\n");
    }

    #[test]
    fn there_is_a_limit_for_each_file() {
        let root = tempdir().unwrap();
        let mut log = Log::new(root.path().to_owned());
        session(&mut log, "a");
        let Place::Session(output) = &log.place else {
            panic!("no session");
        };
        let path = output.path.clone();
        let line = format!("{}\n", "x".repeat(99_999));
        for _ in 0..150 {
            log.write(&line);
        }
        let text = fs::read_to_string(path).unwrap();
        assert!((9_900_000..10_001_000).contains(&text.len()));
        assert_eq!(
            text.lines()
                .filter(|line| line.contains("too much"))
                .count(),
            1
        );
        assert!(text.lines().last().unwrap().contains("too much"));
        session(&mut log, "b");
        log.write("again\n");
        let Place::Session(output) = &log.place else {
            panic!("no session");
        };
        let text = fs::read_to_string(&output.path).unwrap();
        assert!(text.ends_with("again\n"));
    }

    #[test]
    fn a_log_that_cannot_be_written_is_given_up() {
        let root = tempdir().unwrap();
        fs::write(root.path().join("file"), "").unwrap();
        let mut log = Log::new(root.path().join("file/log"));
        log.write("one\n");
        assert!(log.has_failed);
        log.write("two\n");
    }
}

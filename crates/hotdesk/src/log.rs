//! `hotdesk log`: shows what hotdesk did, together with the system log of the VM.

use std::{
    collections::HashSet,
    env,
    io::{self, BufWriter, ErrorKind, IsTerminal, Write, stdout},
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::{Arc, atomic::AtomicBool, mpsc::sync_channel},
    thread::{sleep, spawn},
    time::{Duration, Instant},
};

use anyhow::{Context, Error, Result, anyhow, bail, ensure};
use hotdesk_folders::real;
use hotdesk_log_files::{Kind, LogFile, list};
use hotdesk_log_view::{Answer, Line, LogReader, PATIENCE, Part, Source, ask, last, merge};
use hotdesk_notice::{notice, printable};
use hotdesk_session::{Contact, Entrance, Outcome, Signals, raise_limit, running};
use humantime::format_rfc3339_seconds;
use rustix::event::{PollFd, PollFlags, Timespec, poll};
use signal_hook::consts::SIGINT;

use crate::{
    cli::{LogAction, LogView},
    list::table,
    projects,
    sessions::{find, with_name},
    settings::{self, Settings},
};

/// How often to look for new messages
const INTERVAL: Duration = Duration::from_millis(100);

/// How often to look for new files, and whether the session still runs
const LONG_INTERVAL: Duration = Duration::from_millis(500);

/// The files that are open besides those with the log, at most
const OTHER_FILES: usize = 100;

/// So that Ctrl-C still works, whatever a VM sends
const MAX_AT_ONCE: usize = 10_000;

/// How a shell says that there is no such command
const MISSING: i32 = 127;

const OTHERS: &str = "'hotdesk log list --all' shows all that there are";

// In front of the lines, if there can be both
const HOST: &str = "host   ";
const JOURNAL: &str = "journal";

pub fn command(action: Option<&LogAction>, view: &LogView) -> Result<Outcome> {
    let home = settings::home()?;
    let cache = hotdesk_places::cache(&home)?;
    let folder = settings::log(&hotdesk_places::state(&home)?);
    let sessions = running(&cache).sessions;
    if let Some(LogAction::List { all }) = action {
        show_files(&sessions, &folder, *all)?;
        return Ok(Outcome::Exited(0));
    }
    let shown = Shown::choose(view, &sessions, &folder, &home)?;
    let entrance = shown.enter(view, &cache)?;
    let result = if view.follow {
        follow(&shown, view, entrance.as_ref(), &cache)
    } else {
        show(&shown, view, entrance.as_ref()).map(|()| Outcome::Exited(0))
    };
    match result {
        // Whoever reads the output does not want more of it.
        Err(error) if is_closed(&error) => Ok(Outcome::Exited(0)),
        result => result,
    }
}

/// The names of all sessions that have a file
pub fn names(folder: &Path) -> Vec<String> {
    let files = list(folder).unwrap_or_default().into_iter();
    let names = files.filter_map(|file| match file.kind {
        Kind::Session { name, .. } => Some(name),
        Kind::Background => None,
    });
    names.collect()
}

fn show_files(sessions: &[Contact], folder: &Path, all: bool) -> Result<()> {
    let titles = ["NAME", "STATE", "PROJECT", "STARTED", "LOG"].map(ToOwned::to_owned);
    let nothing = || "-".to_owned();
    let path = |path: PathBuf| path.to_string_lossy().into_owned();
    let mut rows = vec![titles];
    for Contact { session, .. } in sessions {
        let started = session.started();
        rows.push([
            session.name.clone(),
            "running".to_owned(),
            session.project.clone(),
            started.map_or_else(nothing, |time| format_rfc3339_seconds(time).to_string()),
            (session.log.as_ref()).map_or_else(nothing, |log| path(folder.join(log))),
        ]);
    }
    let is_running = |file: &LogFile| {
        let mut logs = sessions.iter().filter_map(|one| one.session.log.as_deref());
        logs.any(|log| log == file.file_name())
    };
    let files = if all { list(folder)? } else { Vec::new() };
    for file in files.into_iter().filter(|file| !is_running(file)) {
        let file_path = path(file.path);
        rows.push(match file.kind {
            Kind::Session {
                name,
                start,
                project,
            } => [
                name,
                "ended".to_owned(),
                project.unwrap_or_else(nothing),
                start,
                file_path,
            ],
            Kind::Background => [
                "background".to_owned(),
                nothing(),
                nothing(),
                nothing(),
                file_path,
            ],
        });
    }
    if let [_] = rows[..] {
        notice(if all {
            "there are no logs"
        } else {
            "there are no running sessions. --all also shows the logs of others"
        });
        return Ok(());
    }
    stdout().write_all(table(&rows, 0..0).as_bytes())?;
    Ok(())
}

/// What the user wants to see
struct Shown<'a> {
    files: Files,
    /// With the journal, if the user wants that
    running: Option<&'a Contact>,
    /// Whether each line says where it comes from
    is_tagged: bool,
}

enum Files {
    /// Of one session, if there is one
    One(Option<PathBuf>),
    /// Those in this folder, also later ones
    Background(PathBuf),
    All(PathBuf),
}

impl<'a> Shown<'a> {
    fn choose(view: &LogView, sessions: &'a [Contact], folder: &Path, home: &Path) -> Result<Self> {
        if view.all || view.background {
            let folder = folder.to_owned();
            return Ok(Self {
                files: if view.all {
                    Files::All(folder)
                } else {
                    Files::Background(folder)
                },
                running: None,
                is_tagged: view.all,
            });
        }
        let project = || -> Result<PathBuf> {
            let current = env::current_dir().context("cannot use the current folder")?;
            Ok(projects::root(&real(&current), home).to_owned())
        };
        let contact = match &view.vm {
            Some(name) => with_name(sessions, name),
            None => find(sessions, &project()?)?,
        };
        if let Some(contact) = contact {
            let log = contact.session.log.as_ref().map(|log| folder.join(log));
            let log = log.filter(|log| log.exists());
            if log.is_none() && !view.journal {
                let message = format!(
                    "the session '{}' has no log on this computer, for example because of HOTDESK_LOG",
                    contact.session.name
                );
                ensure!(!view.host, message);
                notice(message);
            }
            return Ok(Self {
                files: Files::One(log.filter(|_| !view.journal)),
                running: Some(contact),
                is_tagged: !view.host && !view.journal,
            });
        }
        // The newest one comes last.
        let mut ended = list(folder)?.into_iter().rev();
        let (ended, what) = if let Some(name) = &view.vm {
            let has_name = |file: &LogFile| matches!(&file.kind, Kind::Session { name: other, .. } if other == name);
            (ended.find(has_name), format!("named '{name}'"))
        } else {
            let project = project()?;
            let ended = ended.find(|file| file.is_of(&project));
            (ended, format!("of {}", project.display()))
        };
        let ended =
            ended.with_context(|| format!("there is no log of a session {what}. {OTHERS}"))?;
        ensure!(
            !view.journal,
            "the session has ended, and the journal of its VM with it"
        );
        Ok(Self {
            files: Files::One(Some(ended.path)),
            running: None,
            is_tagged: false,
        })
    }

    /// The way to the journal of the VM. The session counts this command among the programs in its VM as long as the result
    /// is there. Without the journal, the rest is still worth seeing, unless the user only wants the journal.
    fn enter(&self, view: &LogView, cache: &Path) -> Result<Option<Entrance>> {
        let Some(contact) = self.running.filter(|_| !view.host) else {
            return Ok(None);
        };
        let enter = || -> Result<Entrance> {
            let tools = Settings::from_environment()?.tools;
            let (contact, cache) = (contact.clone(), cache.to_owned());
            let (sender, receiver) = sync_channel(1);
            // This waits until the VM is ready.
            spawn(move || sender.send(contact.enter(&cache, &tools)).is_ok());
            let entrance = receiver.recv_timeout(PATIENCE);
            entrance.map_err(|_| anyhow!("it is not ready yet"))?
        };
        match enter() {
            Err(error) if !view.journal => {
                notice(format!("cannot show the journal of the VM: {error:#}"));
                Ok(None)
            }
            entrance => entrance.map(Some),
        }
    }

    /// The files at this moment, each with what stands in front of its lines
    fn now(&self) -> Result<Vec<(Option<String>, PathBuf)>> {
        let (folder, is_all) = match &self.files {
            Files::One(file) => {
                let tag = self.is_tagged.then(|| HOST.to_owned());
                return Ok(file
                    .iter()
                    .map(|file| (tag.clone(), file.clone()))
                    .collect());
            }
            Files::Background(folder) => (folder, false),
            Files::All(folder) => (folder, true),
        };
        let files = list(folder)?.into_iter();
        let files = files.filter_map(|file| match file.kind {
            Kind::Session { name, .. } => is_all.then(|| (Some(printable(&name)), file.path)),
            Kind::Background => Some((is_all.then(|| "background".to_owned()), file.path)),
        });
        Ok(files.collect())
    }
}

/// Whether the session ends, and everything in its VM with it
fn ends(entrance: &Entrance) -> bool {
    let mut end = [PollFd::new(&entrance.end, PollFlags::IN)];
    poll(&mut end, Some(&Timespec::default())).is_ok_and(|count| count > 0)
}

/// The files that are shown, each opened once, whatever it is called later
#[derive(Default)]
struct Readers {
    readers: Vec<(Option<String>, LogReader)>,
    known: HashSet<(u64, u64)>,
}

impl Readers {
    fn add_new(&mut self, shown: &Shown) -> Result<()> {
        let files = shown.now()?;
        raise_limit(self.readers.len() + files.len() + OTHER_FILES);
        for (tag, path) in files {
            // It may have been deleted at this moment.
            let Ok(metadata) = path.metadata() else {
                continue;
            };
            if self.known.insert((metadata.dev(), metadata.ino())) {
                let reader = LogReader::open(&path)
                    .with_context(|| format!("cannot read {}", path.display()))?;
                self.readers.push((tag, reader));
            }
        }
        Ok(())
    }

    fn sources(&mut self) -> impl Iterator<Item = Source<'_>> {
        self.readers
            .iter_mut()
            .map(|(tag, reader)| tagged(reader, tag.as_deref()))
    }
}

fn tagged<'a>(lines: impl Iterator<Item = Line> + 'a, tag: Option<&'a str>) -> Source<'a> {
    Box::new(lines.map(move |line| line.tagged(tag)))
}

/// Writes everything that is there. Returns where the journal goes on.
fn show_existing(
    output: &mut dyn Write,
    readers: &mut Readers,
    shown: &Shown,
    count: Option<usize>,
    entrance: Option<&Entrance>,
) -> Result<Option<String>> {
    let part = count.map_or(Part::All, Part::Last);
    let journal = entrance.map(|entrance| ask(&entrance.connection, part));
    let mut journal = journal.transpose()?;
    let mut sources: Vec<_> = readers.sources().collect();
    if let Some(journal) = &mut journal {
        sources.push(tagged(journal.all(), shown.is_tagged.then_some(JOURNAL)));
    }
    let lines = merge(sources);
    match count {
        Some(count) => write_lines(output, last(lines, count))?,
        None => write_lines(output, lines)?,
    };
    output.flush()?;
    let Some(journal) = journal else {
        return Ok(None);
    };
    let (is_complete, cursor) = journal.finish()?;
    if !is_complete {
        let error = anyhow!(
            "the journal of the VM may not be complete, because it could not be read to its end"
        );
        // It is all that the user wants to see.
        ensure!(shown.is_tagged, error);
        notice(error);
    }
    Ok(cursor)
}

/// Returns how many there were.
fn write_lines(output: &mut dyn Write, lines: impl IntoIterator<Item = Line>) -> io::Result<usize> {
    let mut count = 0;
    for line in lines {
        writeln!(output, "{line}")?;
        count += 1;
    }
    Ok(count)
}

/// Whether nobody reads the output any more
fn is_closed(error: &Error) -> bool {
    let error = error.downcast_ref::<io::Error>();
    error.is_some_and(|error| error.kind() == ErrorKind::BrokenPipe)
}

fn show(shown: &Shown, view: &LogView, entrance: Option<&Entrance>) -> Result<()> {
    let mut readers = Readers::default();
    readers.add_new(shown)?;
    let mut write = |output: &mut dyn Write| {
        show_existing(output, &mut readers, shown, view.lines, entrance).map(drop)
    };
    let Some((name, mut pager)) = pager()? else {
        return write(&mut BufWriter::new(stdout().lock()));
    };
    // The pager decides what Ctrl-C means, and hotdesk stays until it ends.
    signal_hook::flag::register(SIGINT, Arc::new(AtomicBool::new(false)))?;
    let input = pager.stdin.take().context("the pager has no input")?;
    let mut input = BufWriter::new(input);
    let result = write(&mut input);
    // This is the end for the pager. What is left has nobody to read it.
    let (input, _) = input.into_parts();
    drop(input);
    let status = pager.wait()?;
    if status.code() == Some(MISSING) {
        bail!("the pager '{name}' was not found. 'PAGER=cat hotdesk log' does without");
    }
    result
}

/// The program that shows long texts to the user. None if there is no terminal, or if the user does not want one.
fn pager() -> Result<Option<(String, Child)>> {
    if !stdout().is_terminal() {
        return Ok(None);
    }
    let name = env::var("PAGER").unwrap_or_else(|_| "less".to_owned());
    if name.trim().is_empty() {
        return Ok(None);
    }
    let mut command = Command::new("/bin/sh");
    command.args(["-c", &name]).stdin(Stdio::piped());
    if env::var_os("LESS").is_none() {
        // Like Git: a text that fits into the window needs no pager, and stays there.
        command.env("LESS", "FX");
    }
    let pager = command.spawn().context("cannot start the pager")?;
    Ok(Some((printable(&name), pager)))
}

/// Shows new messages until the session ends. Without a single session, only the user ends this.
fn follow(
    shown: &Shown,
    view: &LogView,
    entrance: Option<&Entrance>,
    cache: &Path,
) -> Result<Outcome> {
    let mut output = BufWriter::new(stdout().lock());
    let mut readers = Readers::default();
    readers.add_new(shown)?;
    // The journal has nothing that belongs before the new messages then.
    let before = entrance.filter(|_| view.lines != Some(0));
    let cursor = show_existing(&mut output, &mut readers, shown, view.lines, before)?;
    let is_single = matches!(shown.files, Files::One(_));
    if is_single && shown.running.is_none() {
        return Ok(Outcome::Exited(0));
    }
    let part = cursor.as_deref().map_or(Part::New, Part::After);
    let journal = entrance.map(|entrance| ask(&entrance.connection, part));
    let mut journal = journal.transpose()?;
    let tag = shown.is_tagged.then_some(JOURNAL);

    let signals = Signals::register()?;
    let mut checked = Instant::now();
    // How often there was nothing new since the session is over
    let mut quiet = 0;
    let mut is_over = false;
    loop {
        // What came first until now, as far as this is known
        let journal_lines = journal.iter_mut();
        let journal_lines = journal_lines.map(|journal| tagged(journal.arrived(), tag));
        let sources = journal_lines.chain(readers.sources());
        let sources = sources.map(|lines| -> Source { Box::new(lines.take(MAX_AT_ONCE)) });
        let count = write_lines(&mut output, merge(sources.collect()))?;
        output.flush()?;
        if journal.as_ref().is_some_and(Answer::has_ended) {
            if !entrance.is_some_and(ends) {
                notice("the journal of the VM has ended early, so nothing more of it follows");
            }
            journal = None;
        }
        if let Some(signal) = signals.stop() {
            return Ok(Outcome::Stopped(signal));
        }
        if is_over && count == 0 {
            // Its last message can come a moment after it is gone.
            quiet += 1;
            if quiet > 1 {
                return Ok(Outcome::Exited(0));
            }
        }
        if checked.elapsed() > LONG_INTERVAL {
            checked = Instant::now();
            readers.add_new(shown)?;
            // After that, its last messages are still shown.
            is_over = shown.running.is_some_and(|one| !one.is_running(cache));
        }
        sleep(INTERVAL);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_closed_output_is_no_error() {
        let error = |kind: ErrorKind| io::Error::from(kind).into();
        assert!(is_closed(&error(ErrorKind::BrokenPipe)));
        assert!(!is_closed(&error(ErrorKind::StorageFull)));
    }
}

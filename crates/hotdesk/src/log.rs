//! `hotdesk log`: shows what hotdesk did, together with the system log of the VM.

use std::{
    cell::Cell,
    collections::HashSet,
    env,
    io::{self, BufWriter, ErrorKind, IsTerminal, Write, stdout},
    iter::from_fn,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::{
        Arc,
        atomic::AtomicBool,
        mpsc::{Receiver, RecvTimeoutError, TryRecvError, sync_channel},
    },
    thread::{JoinHandle, sleep, spawn},
    time::{Duration, Instant},
};

use anyhow::{Context, Error, Result, anyhow, bail, ensure};
use hotdesk_folders::real;
use hotdesk_journal::{Journal, Part, command as journal_command};
use hotdesk_log_files::{Kind, LogFile, list};
use hotdesk_log_view::{Line, LogReader, last, merge};
use hotdesk_notice::{notice, printable};
use hotdesk_session::{Contact, Entrance, Outcome, Signals, raise_limit, running};
use hotdesk_ssh::{Client, Connection};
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

/// How many lines can wait to be shown. After that, the VM has to wait.
const MAX_WAITING: usize = 1000;

/// How long to wait for the VM, which can hang. The rest is worth seeing without it.
const PATIENCE: Duration = Duration::from_secs(3);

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
    let journal = shown.open_journal(view, &cache)?;
    if view.follow {
        follow(&shown, view, journal.as_ref(), &cache)
    } else {
        show(&shown, view, journal.as_ref())?;
        Ok(Outcome::Exited(0))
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
                in_list(&start),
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

/// The start in the name of a file has no colons.
fn in_list(start: &str) -> String {
    match start.split_once('T') {
        Some((day, time)) => format!("{day}T{}Z", time.replace('-', ":")),
        None => start.to_owned(),
    }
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

    /// A way to the journal of the VM. Without it, the rest is still worth seeing, unless the user only wants the journal.
    fn open_journal(&self, view: &LogView, cache: &Path) -> Result<Option<Way>> {
        let Some(contact) = self.running.filter(|_| !view.host) else {
            return Ok(None);
        };
        let open = || -> Result<Way> {
            let tools = Settings::from_environment()?.tools;
            let (contact, cache) = (contact.clone(), cache.to_owned());
            let (sender, receiver) = sync_channel(1);
            // This waits until the VM is ready.
            spawn(move || sender.send(contact.enter(&cache, &tools)).is_ok());
            let entrance = receiver
                .recv_timeout(PATIENCE)
                .map_err(|_| anyhow!("it is not ready yet"))??;
            let connection = Connection {
                // The user in the VM cannot read everything.
                user: "root".into(),
                ..entrance.connection.clone()
            };
            Ok(Way {
                connection,
                entrance,
            })
        };
        match open() {
            Err(error) if !view.journal => {
                notice(format!("cannot show the journal of the VM: {error:#}"));
                Ok(None)
            }
            way => way.map(Some),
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

/// Leads to the VM.
struct Way {
    connection: Connection,
    /// The session counts this command among the programs in its VM as long as this is there.
    entrance: Entrance,
}

impl Way {
    fn ask(&self, part: Part) -> Result<Answer> {
        let mut ssh = self.connection.script(journal_command(part).as_ref());
        ssh.stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        let mut client = Client::start(&mut ssh)?;
        let output = client.0.stdout.take().context("ssh has no output")?;
        let (sender, lines) = sync_channel(MAX_WAITING);
        let mut journal = Journal::new(output);
        let reader = spawn(move || {
            for line in journal.by_ref() {
                if sender.send(line).is_err() {
                    break;
                }
            }
            journal.cursor().map(ToOwned::to_owned)
        });
        Ok(Answer {
            client,
            lines,
            reader,
        })
    }

    /// Whether the session ends, and everything in its VM with it
    fn is_over(&self) -> bool {
        let mut end = [PollFd::new(&self.entrance.end, PollFlags::IN)];
        poll(&mut end, Some(&Timespec::default())).is_ok_and(|count| count > 0)
    }
}

/// What the journal says. Everything about it ends when the client is dropped.
struct Answer {
    client: Client,
    lines: Receiver<Line>,
    /// Returns the cursor of the last entry.
    reader: JoinHandle<Option<String>>,
}

/// Whether it ends by itself, and with success
fn succeeds(client: &mut Client) -> Result<bool> {
    let start = Instant::now();
    loop {
        match client.exit()? {
            Some(status) => return Ok(status.success()),
            None if start.elapsed() > PATIENCE => return Ok(false),
            None => sleep(Duration::from_millis(5)),
        }
    }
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

    fn sources(&mut self) -> impl Iterator<Item = Box<dyn Iterator<Item = Line> + '_>> {
        self.readers
            .iter_mut()
            .map(|(tag, reader)| tagged(reader, tag.as_deref()))
    }
}

fn tagged<'a>(
    lines: impl Iterator<Item = Line> + 'a,
    tag: Option<&'a str>,
) -> Box<dyn Iterator<Item = Line> + 'a> {
    match tag {
        Some(tag) => Box::new(lines.map(move |line| line.tagged(tag))),
        None => Box::new(lines),
    }
}

/// Writes everything that is there. Returns where the journal goes on.
fn show_existing(
    output: &mut dyn Write,
    readers: &mut Readers,
    shown: &Shown,
    count: Option<usize>,
    way: Option<&Way>,
) -> Result<Option<String>> {
    let part = count.map_or(Part::All, Part::Last);
    let answer = way.map(|way| way.ask(part)).transpose()?;
    let is_late = Cell::new(false);
    let mut sources: Vec<_> = readers.sources().collect();
    if let Some(Answer { lines, .. }) = &answer {
        let lines = from_fn(|| {
            let line = lines.recv_timeout(PATIENCE);
            is_late.set(line == Err(RecvTimeoutError::Timeout));
            line.ok()
        });
        sources.push(tagged(lines, shown.is_tagged.then_some(JOURNAL)));
    }
    let lines = merge(sources);
    match count {
        Some(count) => write_lines(output, last(lines, count))?,
        None => write_lines(output, lines)?,
    }
    output.flush()?;
    let Some(mut answer) = answer else {
        return Ok(None);
    };
    if is_late.get() || !succeeds(&mut answer.client)? {
        let error = anyhow!(
            "the journal of the VM may not be complete, because it could not be read to its end"
        );
        // It is all that the user wants to see.
        ensure!(shown.is_tagged, error);
        notice(error);
    }
    // This ends the reader, whatever it waits for.
    drop((answer.client, answer.lines));
    Ok(answer.reader.join().unwrap_or_default())
}

fn write_lines(output: &mut dyn Write, lines: impl IntoIterator<Item = Line>) -> io::Result<()> {
    for line in lines {
        writeln!(output, "{}", line.text)?;
    }
    Ok(())
}

/// Whoever reads the output does not want more of it.
fn unless_closed<T: Default>(result: Result<T>) -> Result<T> {
    match result {
        Err(error)
            if (error.downcast_ref::<io::Error>())
                .is_some_and(|error| error.kind() == ErrorKind::BrokenPipe) =>
        {
            Ok(T::default())
        }
        result => result,
    }
}

fn show(shown: &Shown, view: &LogView, way: Option<&Way>) -> Result<()> {
    let mut readers = Readers::default();
    readers.add_new(shown)?;
    let mut write = |output: &mut dyn Write| {
        unless_closed(show_existing(output, &mut readers, shown, view.lines, way)).map(drop)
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
fn follow(shown: &Shown, view: &LogView, way: Option<&Way>, cache: &Path) -> Result<Outcome> {
    let mut output = BufWriter::new(stdout().lock());
    let mut readers = Readers::default();
    readers.add_new(shown)?;
    // The journal has nothing that belongs before the new messages then.
    let before = way.filter(|_| view.lines != Some(0));
    let existing = show_existing(&mut output, &mut readers, shown, view.lines, before);
    let done = Ok(Outcome::Exited(0));
    let cursor = match existing {
        Err(error) => return unless_closed::<()>(Err(error)).and(done),
        Ok(cursor) => cursor,
    };
    let is_single = matches!(shown.files, Files::One(_));
    if is_single && shown.running.is_none() {
        return done;
    }
    let part = cursor.as_deref().map_or(Part::New, Part::After);
    let mut journal = way
        .map(|way| Ok::<_, Error>((way, way.ask(part)?)))
        .transpose()?;
    let tag = shown.is_tagged.then_some(JOURNAL);

    let signals = Signals::register()?;
    let mut checked = Instant::now();
    // How often there was nothing new since the session is over
    let mut quiet = 0;
    let mut is_over = false;
    loop {
        // What came first until now, as far as this is known
        let mut lines = Vec::new();
        if let Some((way, answer)) = &journal {
            let mut has_ended = false;
            let received = from_fn(|| {
                let line = answer.lines.try_recv();
                has_ended = line == Err(TryRecvError::Disconnected);
                line.ok()
            });
            lines.extend(tagged(received, tag).take(MAX_AT_ONCE));
            if has_ended {
                if !way.is_over() {
                    notice("the journal of the VM has ended early, so nothing more of it follows");
                }
                journal = None;
            }
        }
        for source in readers.sources() {
            lines.extend(source.take(MAX_AT_ONCE));
        }
        let is_quiet = lines.is_empty();
        lines.sort_by_key(|line| line.time);
        let written = write_lines(&mut output, lines).and_then(|()| output.flush());
        if written.is_err() {
            return unless_closed(written.map_err(Into::into)).and(done);
        }
        if let Some(signal) = signals.stop() {
            return Ok(Outcome::Stopped(signal));
        }
        if is_over && is_quiet {
            // Its last message can come a moment after it is gone.
            quiet += 1;
            if quiet > 1 {
                return done;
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
    fn the_start_is_shown_as_a_time() {
        assert_eq!(in_list("2026-12-30T14-05-12"), "2026-12-30T14:05:12Z");
        // Somebody else has named the file.
        assert_eq!(in_list("0"), "0");
    }

    #[test]
    fn a_closed_output_is_no_error() {
        let error = |kind: ErrorKind| Err::<(), _>(io::Error::from(kind).into());
        assert!(unless_closed(error(ErrorKind::BrokenPipe)).is_ok());
        assert!(unless_closed(error(ErrorKind::StorageFull)).is_err());
    }
}

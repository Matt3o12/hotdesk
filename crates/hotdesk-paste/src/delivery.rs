//! What happens on Ctrl+V: copies what is in the clipboard, and gives it to the VM.

use std::{
    ffi::{OsStr, OsString},
    fmt::Write,
    fs::{self, File},
    path::{Path, PathBuf},
    process::ChildStdout,
    time::{Duration, Instant},
};

use anyhow::Result;
use hotdesk_clipboard::{CONTENT, COPY, Copied, Message, OpenFile, Outcome};
use hotdesk_dialog::{Choice, Dialog, Reply, Subject};

use crate::{
    IsFree, Setup,
    name::{quoted, safe},
    process::Processes,
    pump::Wait,
};

/// The keyboard waits for these, so they are short. Usually, both take a fraction of a second.
const COPY_TIMEOUT: Duration = Duration::from_secs(3);
const SEND_TIMEOUT: Duration = Duration::from_secs(5);

/// Where the copies of files are in the VM
const FILES: &str = "/tmp/pasted";

/// Where `wl-paste` looks for an image, see nix/vm-image/files/usr/lib/hotdesk/wl-paste.
const IMAGES: &str = "/tmp/.hotdesk-clipboard";

/// How long a program can fetch an image, in seconds. A few milliseconds are enough for one that reacts to the key.
const OFFER: u32 = 5;

const CANNOT_ASK: &str = "this terminal cannot show a dialog, so only files from folders that the VM can read, or \
                          that the configuration allows, can be pasted";

#[derive(Debug, PartialEq, Eq)]
pub enum Reaction {
    /// The key goes on as if nobody had seen it.
    PassOn,
    /// This text is pasted instead.
    Paste(String),
    /// The user does not want it any more.
    Cancel,
    /// The session ends.
    Stop,
}

/// Waits for the output of a program, and notices what the user does in the meantime.
pub trait Waiter {
    fn wait(&mut self, output: &ChildStdout, deadline: Instant) -> Wait;
}

pub trait User: Waiter {
    /// False if it is already clear that this is not possible. Otherwise, [`User::ask`] finds out.
    fn can_be_asked(&self) -> bool;
    fn ask(&mut self, dialog: &Dialog) -> Reply;
}

/// What a paste needs from the host and the VM
pub trait Programs {
    type Job: Job;
    /// Starts the program that reads the clipboard. The folder for its copy is gone when the job is.
    fn copy(&self, folder: PathBuf) -> Result<Self::Job>;
    /// Runs a script in the VM, and gives it this content.
    fn send(&self, script: &OsStr, content: File) -> Result<Self::Job>;
}

/// A program whose output matters. Dropping this ends it, without waiting. The input stays open, after the content if
/// there is one.
pub trait Job {
    fn say(&mut self, line: &str) -> Result<()>;
    /// After the content, if that is still on its way
    fn close_input(&mut self);
    /// The program notices this the next time that it says something.
    fn ignore_output(&mut self);
    fn line(&mut self, deadline: Instant, waiter: &mut impl Waiter) -> Line;
}

#[derive(Debug, PartialEq, Eq)]
pub enum Line {
    Text(Vec<u8>),
    /// The program has not said anything in time.
    Late,
    /// It has ended without another line.
    End,
    /// The user has pressed Ctrl+C.
    Cancel,
    /// The session ends.
    Stop,
}

pub struct Delivery<P: Programs = Processes> {
    programs: P,
    folder: PathBuf,
    is_free: Box<IsFree>,
    delay: Duration,
    count: usize,
    /// macOS may still ask the user about it, and the answer would not count if it was gone.
    late: Option<P::Job>,
    /// Images that may still be in the VM. These programs end when they are deleted.
    offers: Vec<P::Job>,
}

impl Delivery {
    pub fn new(setup: Setup) -> Self {
        let programs = Processes {
            clipboard: setup.clipboard,
            run: setup.run,
        };
        Self::with(programs, setup.folder, setup.is_free, setup.delay)
    }
}

impl<P: Programs> Delivery<P> {
    fn with(programs: P, folder: PathBuf, is_free: Box<IsFree>, delay: Duration) -> Self {
        Self {
            programs,
            folder,
            is_free,
            delay,
            count: 0,
            late: None,
            offers: Vec::new(),
        }
    }

    pub fn react(&mut self, user: &mut impl User) -> Reaction {
        self.late = None;
        self.count += 1;
        if let Some(reaction) = self.withdraw(user) {
            return reaction;
        }
        // Without a copy, this is like a key that hotdesk does not know.
        self.deliver(user).unwrap_or(Reaction::PassOn)
    }

    /// Deletes earlier images in the VM, because the program would take them for what is in the clipboard now.
    fn withdraw(&mut self, user: &mut impl User) -> Option<Reaction> {
        self.offers.iter_mut().for_each(P::Job::close_input);
        let deadline = Instant::now() + SEND_TIMEOUT;
        while let Some(offer) = self.offers.last_mut() {
            match offer.line(deadline, user) {
                Line::Text(_) => {}
                Line::End => {
                    self.offers.pop();
                }
                Line::Late => return Some(refusal("the VM does not delete the image before this")),
                Line::Cancel => return Some(Reaction::Cancel),
                Line::Stop => return Some(Reaction::Stop),
            }
        }
        None
    }

    fn deliver(&mut self, user: &mut impl User) -> Result<Reaction> {
        let folder = self.folder.join(self.count.to_string());
        fs::create_dir_all(&folder)?;
        let mut job = self.programs.copy(folder.clone())?;

        let mut deadline = Instant::now() + COPY_TIMEOUT;
        // Whether the VM must not learn anything about the files, not even that they exist
        let mut is_secret = false;
        let mut reading = None;
        let mut is_converting = false;
        let mut is_found = false;
        let outcome = loop {
            match job.line(deadline, user) {
                Line::Text(line) => match serde_json::from_slice(&line)? {
                    Message::Found => is_found = true,
                    Message::Reading(name) => reading = Some(name),
                    Message::Files(files) => {
                        is_secret = !self.are_free(files.iter());
                        if is_secret && !user.can_be_asked() {
                            return Ok(refusal(CANNOT_ASK));
                        }
                        job.say(COPY)?;
                    }
                    Message::Open(files) => {
                        if !self.are_free(files.iter().map(|file| &file.path)) {
                            match user.ask(&dialog(&files, self.delay)) {
                                Reply::Chosen(_) => {}
                                Reply::Declined => return Ok(Reaction::Cancel),
                                Reply::Expired => {
                                    return Ok(refusal(
                                        "nothing was pasted, because nobody has answered",
                                    ));
                                }
                                Reply::Impossible => return Ok(refusal(CANNOT_ASK)),
                                Reply::Stopped => return Ok(Reaction::Stop),
                            }
                            // The user knows them, and has agreed.
                            is_secret = false;
                            deadline = Instant::now() + COPY_TIMEOUT;
                        }
                        job.say(COPY)?;
                    }
                    Message::Converting => is_converting = true,
                    Message::Done(outcome) => break outcome,
                },
                Line::Late if is_converting => {
                    return Ok(refusal("it takes too long to convert the image"));
                }
                Line::Late => {
                    job.close_input();
                    job.ignore_output();
                    self.late = Some(job);
                    if is_secret {
                        return Ok(refusal(
                            "this cannot be read yet. Paste it again when it is downloaded and macOS does not ask for \
                             permission any more",
                        ));
                    }
                    // Otherwise, it could be text, and there is nothing to say.
                    return Ok(reading.map_or(Reaction::PassOn, |name| {
                        refusal(&format!(
                            "{} is not ready yet. Paste it again when it is downloaded and macOS does not ask for \
                             permission any more",
                            safe(&name)
                        ))
                    }));
                }
                Line::End if is_found => {
                    return Ok(refusal(
                        "the image or file cannot be read safely. Maybe hotdesk itself runs in a sandbox",
                    ));
                }
                Line::End => return Ok(Reaction::PassOn),
                Line::Cancel => return Ok(Reaction::Cancel),
                Line::Stop => return Ok(Reaction::Stop),
            }
        };
        let content = || File::open(folder.join(CONTENT));
        match outcome {
            Outcome::Nothing => Ok(Reaction::PassOn),
            Outcome::Refused { .. } if is_secret => Ok(refusal(
                "this cannot be pasted. It has to be a readable file of up to 100 MB, and neither a folder nor a link",
            )),
            Outcome::Refused { name, reason } => Ok(refusal(&match name {
                Some(name) => format!("{} {reason}", safe(&name)),
                None => reason,
            })),
            Outcome::Image(kind) => self.send_image(content()?, kind.name(), user),
            Outcome::Files(files) => self.send_files(content()?, &files, user),
        }
    }

    fn are_free<'a>(&self, mut files: impl Iterator<Item = &'a String>) -> bool {
        files.all(|file| (self.is_free)(Path::new(file)))
    }

    fn send_image(&mut self, image: File, kind: &str, user: &mut impl User) -> Result<Reaction> {
        let script = offer(self.count, kind, image.metadata()?.len());
        let mut job = self.programs.send(&script, image)?;
        let reaction = match job.line(Instant::now() + SEND_TIMEOUT, user) {
            Line::Text(_) => {
                self.offers.push(job);
                return Ok(Reaction::PassOn);
            }
            Line::End => return Ok(refusal("the image cannot be stored in the VM")),
            Line::Late => refusal("it takes too long to copy the image into the VM"),
            Line::Cancel => Reaction::Cancel,
            Line::Stop => return Ok(Reaction::Stop),
        };
        // It may still arrive, and is deleted then.
        job.close_input();
        self.offers.push(job);
        Ok(reaction)
    }

    fn send_files(
        &mut self,
        content: File,
        files: &[Copied],
        user: &mut impl User,
    ) -> Result<Reaction> {
        let (script, paths) = store(self.count, files);
        let mut job = self.programs.send(&script, content)?;
        job.close_input();
        Ok(match job.line(Instant::now() + SEND_TIMEOUT, user) {
            Line::Text(_) => Reaction::Paste(paths),
            Line::End => refusal("this cannot be stored in the VM. Maybe its disk is full"),
            Line::Late => refusal("it takes too long to copy this into the VM"),
            Line::Cancel => Reaction::Cancel,
            Line::Stop => Reaction::Stop,
        })
    }
}

/// Asks about all of the files at once, also if the VM can read some of them.
fn dialog(files: &[OpenFile], delay: Duration) -> Dialog {
    let (these, them) = match files {
        [_] => ("this file".to_owned(), "it"),
        _ => (format!("these {} files", files.len()), "them"),
    };
    let subjects = files.iter().map(|file| Subject {
        name: file.path.clone(),
        details: size(file.size),
    });
    Dialog {
        title: format!("Paste {these} into the VM?"),
        subjects: subjects.collect(),
        text: format!("The agent will be able to read {them}."),
        choices: vec![Choice {
            key: 'y',
            meaning: "paste",
        }],
        otherwise: "cancel",
        delay,
    }
}

fn size(bytes: u64) -> String {
    let mut value = bytes;
    let mut rest = 0;
    let mut unit = "bytes";
    for next in ["kB", "MB", "GB", "TB"] {
        if value < 1000 {
            break;
        }
        rest = value % 1000 / 100;
        value /= 1000;
        unit = next;
    }
    match (unit, value) {
        ("bytes", 1) => "1 byte".to_owned(),
        ("bytes", _) => format!("{value} bytes"),
        _ => format!("{value}.{rest} {unit}"),
    }
}

/// The message takes the place of the path. A program with a full-screen interface cannot overwrite it there, and it
/// does not damage what that shows.
fn refusal(reason: &str) -> Reaction {
    Reaction::Paste(format!("{} ", quoted(reason)))
}

/// Receives an image that can be read for a short time, or until the input is closed. It is complete when it gets its
/// name, and it is deleted however this ends.
fn offer(number: usize, kind: &str, size: u64) -> OsString {
    let path = format!("{IMAGES}/{number}.{kind}");
    format!(
        "umask 077; trap 'rm -f {path} {path}.new' EXIT; trap 'exit 1' HUP INT PIPE TERM; mkdir -p {IMAGES} && \
         head -c {size} > {path}.new && [ $(stat -c %s {path}.new) = {size} ] && mv {path}.new {path} && echo ok && \
         timeout {OFFER} cat > /dev/null"
    )
    .into()
}

/// Receives files, and the text that says where they are. Each has a folder of its own, because names can be the same.
fn store(number: usize, files: &[Copied]) -> (OsString, String) {
    let mut script = "umask 077; set -e".to_owned();
    let mut paths = String::new();
    for (position, file) in files.iter().enumerate() {
        let folder = match files {
            [_] => format!("{FILES}/{number}"),
            _ => format!("{FILES}/{number}-{}", position + 1),
        };
        // Such a name needs no quotes.
        let path = format!("{folder}/{}", safe(&file.name));
        let size = file.size;
        let _ = write!(
            script,
            "; mkdir -p {folder}; head -c {size} > {path}; [ $(stat -c %s {path}) = {size} ]"
        );
        paths.push_str(&path);
        paths.push(' ');
    }
    script.push_str("; echo ok");
    (script.into(), paths)
}

#[cfg(test)]
mod tests {
    use super::*;
    use hotdesk_clipboard::Kind;
    use std::{cell::RefCell, collections::VecDeque, rc::Rc};
    use tempfile::TempDir;

    /// What has happened, in this order
    #[derive(Default)]
    struct Log {
        events: Vec<String>,
        scripts: Vec<OsString>,
        /// Until when somebody was willing to wait for each line
        deadlines: Vec<Instant>,
    }

    /// Stands in for the program that reads the clipboard and for the VM. Each of the next jobs says these lines.
    #[derive(Default)]
    struct Fake {
        content: &'static str,
        copies: RefCell<VecDeque<Vec<Line>>>,
        sent: RefCell<VecDeque<Vec<Line>>>,
        log: Rc<RefCell<Log>>,
    }

    struct FakeJob {
        name: &'static str,
        lines: VecDeque<Line>,
        log: Rc<RefCell<Log>>,
    }

    impl Fake {
        fn start(&self, name: &'static str, jobs: &RefCell<VecDeque<Vec<Line>>>) -> FakeJob {
            let lines = jobs
                .borrow_mut()
                .pop_front()
                .expect("this job is unexpected");
            let job = FakeJob {
                name,
                lines: lines.into(),
                log: self.log.clone(),
            };
            job.note("starts");
            job
        }
    }

    impl Programs for Fake {
        type Job = FakeJob;

        fn copy(&self, folder: PathBuf) -> Result<FakeJob> {
            fs::write(folder.join(CONTENT), self.content)?;
            Ok(self.start("copy", &self.copies))
        }

        fn send(&self, script: &OsStr, content: File) -> Result<FakeJob> {
            assert_eq!(std::io::read_to_string(content)?, self.content);
            self.log.borrow_mut().scripts.push(script.to_owned());
            Ok(self.start("vm", &self.sent))
        }
    }

    impl FakeJob {
        fn note(&self, event: &str) {
            let event = format!("{} {event}", self.name);
            self.log.borrow_mut().events.push(event);
        }
    }

    impl Job for FakeJob {
        fn say(&mut self, line: &str) -> Result<()> {
            self.note(&format!("hears {line}"));
            Ok(())
        }

        fn close_input(&mut self) {
            self.note("hears the end");
        }

        fn ignore_output(&mut self) {
            self.note("is ignored");
        }

        fn line(&mut self, deadline: Instant, _: &mut impl Waiter) -> Line {
            self.log.borrow_mut().deadlines.push(deadline);
            self.lines.pop_front().expect("nobody should ask any more")
        }
    }

    impl Drop for FakeJob {
        fn drop(&mut self) {
            self.note("is dropped");
        }
    }

    /// Answers a dialog, and remembers it
    struct Asked {
        is_possible: bool,
        /// Nothing if there should be no dialog
        reply: Option<Reply>,
        dialogs: Vec<Dialog>,
        answered: Option<Instant>,
    }

    impl Asked {
        fn new(is_possible: bool, reply: Option<Reply>) -> Self {
            Self {
                is_possible,
                reply,
                dialogs: Vec::new(),
                answered: None,
            }
        }
    }

    impl Waiter for Asked {
        fn wait(&mut self, _: &ChildStdout, _: Instant) -> Wait {
            unreachable!("there is no real program")
        }
    }

    impl User for Asked {
        fn can_be_asked(&self) -> bool {
            self.is_possible
        }

        fn ask(&mut self, dialog: &Dialog) -> Reply {
            self.dialogs.push(dialog.clone());
            let reply = self.reply.expect("this dialog is unexpected");
            // Later than everything before it
            std::thread::sleep(Duration::from_millis(1));
            self.answered = Some(Instant::now());
            reply
        }
    }

    struct Paste {
        _folder: TempDir,
        delivery: Delivery<Fake>,
        log: Rc<RefCell<Log>>,
    }

    impl Paste {
        /// `content` is what gets copied.
        fn new(content: &'static str) -> Self {
            let folder = TempDir::new().unwrap();
            let programs = Fake {
                content,
                ..Fake::default()
            };
            Self {
                log: programs.log.clone(),
                delivery: Delivery::with(
                    programs,
                    folder.path().join("copies"),
                    Box::new(|file| file.starts_with("/shared")),
                    Duration::from_secs(7),
                ),
                _folder: folder,
            }
        }

        /// What the next job in the VM says
        fn vm(&mut self, lines: impl Into<Vec<Line>>) -> &mut Self {
            self.delivery
                .programs
                .sent
                .get_mut()
                .push_back(lines.into());
            self
        }

        fn react(&mut self, copy: impl Into<Vec<Line>>) -> Reaction {
            self.react_with(copy, &mut Asked::new(true, None))
        }

        fn react_with(&mut self, copy: impl Into<Vec<Line>>, user: &mut Asked) -> Reaction {
            self.delivery
                .programs
                .copies
                .get_mut()
                .push_back(copy.into());
            self.delivery.react(user)
        }

        /// What has happened since the last time
        fn events(&self) -> Vec<String> {
            std::mem::take(&mut self.log.borrow_mut().events)
        }
    }

    fn say(message: &Message) -> Line {
        Line::Text(serde_json::to_vec(message).unwrap())
    }

    fn done(outcome: Outcome) -> Line {
        say(&Message::Done(outcome))
    }

    fn image() -> [Line; 1] {
        [done(Outcome::Image(Kind::Jpeg))]
    }

    fn copied(files: &[(&str, u64)]) -> Line {
        let files = files.iter().map(|(name, size)| Copied {
            name: (*name).to_owned(),
            size: *size,
        });
        done(Outcome::Files(files.collect()))
    }

    fn refused(name: Option<&str>, reason: &str) -> Line {
        done(Outcome::Refused {
            name: name.map(ToOwned::to_owned),
            reason: reason.to_owned(),
        })
    }

    fn reading(name: &str) -> Line {
        say(&Message::Reading(name.to_owned()))
    }

    fn ok() -> Line {
        Line::Text(b"ok\n".into())
    }

    fn message(reaction: Reaction) -> String {
        match reaction {
            Reaction::Paste(message) => message,
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn text_or_a_broken_program_changes_nothing() {
        for lines in [
            vec![done(Outcome::Nothing)],
            vec![say(&Message::Found), done(Outcome::Nothing)],
            vec![Line::End],
            vec![Line::Text(b"surprise\n".into())],
        ] {
            let description = format!("{lines:?}");
            let reaction = Paste::new("").react(lines);
            assert_eq!(reaction, Reaction::PassOn, "{description}");
        }
    }

    #[test]
    fn an_image_is_there_before_the_key_and_gone_before_the_next() {
        let mut paste = Paste::new("image");
        assert_eq!(paste.vm([ok(), Line::End]).react(image()), Reaction::PassOn);
        assert_eq!(
            paste.events(),
            ["copy starts", "vm starts", "copy is dropped"]
        );
        assert_eq!(paste.vm([ok(), Line::End]).react(image()), Reaction::PassOn);
        let ended = ["vm hears the end", "vm is dropped"];
        assert_eq!(paste.events()[..3], [&ended[..], &["copy starts"]].concat());
        assert_eq!(paste.react([done(Outcome::Nothing)]), Reaction::PassOn);
        assert_eq!(paste.events()[..2], ended);
        let scripts = [1, 2].map(|number| offer(number, "jpeg", 5));
        assert_eq!(paste.log.borrow().scripts, scripts);
    }

    #[test]
    fn a_slow_vm_does_not_keep_an_image() {
        for (line, expected) in [
            (
                Line::Late,
                refusal("it takes too long to copy the image into the VM"),
            ),
            (Line::Cancel, Reaction::Cancel),
        ] {
            let mut paste = Paste::new("image");
            // Later, the image is there after all.
            paste.vm([line, ok(), Line::End]);
            assert_eq!(paste.react(image()), expected);
            assert_eq!(paste.events()[2..], ["vm hears the end", "copy is dropped"]);
            assert_eq!(paste.react([done(Outcome::Nothing)]), Reaction::PassOn);
            let events = ["vm hears the end", "vm is dropped", "copy starts"];
            assert_eq!(paste.events()[..3], events);
        }
    }

    #[test]
    fn nothing_is_pasted_while_the_last_image_is_still_there() {
        for (line, expected) in [
            (
                Line::Late,
                refusal("the VM does not delete the image before this"),
            ),
            (Line::Cancel, Reaction::Cancel),
            (Line::Stop, Reaction::Stop),
        ] {
            let mut paste = Paste::new("image");
            paste.vm([ok(), ok(), ok(), line, Line::End]).react(image());
            // Nobody even looks at the clipboard.
            assert_eq!(paste.delivery.react(&mut Asked::new(true, None)), expected);
            assert_eq!(paste.react([done(Outcome::Nothing)]), Reaction::PassOn);
        }
    }

    #[test]
    fn an_image_that_the_vm_cannot_store() {
        let reaction = Paste::new("image").vm([Line::End]).react(image());
        let message = "'[hotdesk: the image cannot be stored in the VM]' ";
        assert_eq!(reaction, Reaction::Paste(message.to_owned()));
    }

    #[test]
    fn ctrl_c_and_the_end_of_the_session_end_it() {
        for (line, expected) in [
            (|| Line::Cancel, Reaction::Cancel),
            (|| Line::Stop, Reaction::Stop),
        ] as [(fn() -> Line, Reaction); 2]
        {
            let mut paste = Paste::new("x");
            assert_eq!(paste.react([line()]), expected);
            assert!(paste.delivery.late.is_none());
            let reaction = paste.vm([line()]).react([copied(&[("x", 1)])]);
            assert_eq!(reaction, expected);
            assert_eq!(paste.vm([line()]).react(image()), expected);
        }
    }

    #[test]
    fn work_ends_but_a_question_stays() {
        let mut paste = Paste::new("");
        let converting = [reading("x"), say(&Message::Converting), Line::Late];
        let text = message(paste.react(converting));
        assert!(text.contains("too long to convert"), "{text}");
        assert_eq!(paste.events(), ["copy starts", "copy is dropped"]);

        assert_eq!(paste.react([Line::Late]), Reaction::PassOn);
        assert_eq!(
            paste.events(),
            ["copy starts", "copy hears the end", "copy is ignored"]
        );
        // Until the next key
        paste.react([done(Outcome::Nothing)]);
        assert_eq!(paste.events()[..2], ["copy is dropped", "copy starts"]);
    }

    #[test]
    fn files() {
        for (files, paths) in [
            (&[("a b\x1b.pdf", 5)][..], "/tmp/pasted/1/a_b_.pdf "),
            (
                &[("x", 2), ("x", 3)],
                "/tmp/pasted/1-1/x /tmp/pasted/1-2/x ",
            ),
        ] {
            let mut paste = Paste::new("hello");
            let reaction = paste.vm([ok()]).react([copied(files)]);
            assert_eq!(reaction, Reaction::Paste(paths.to_owned()));
            // The script has to notice the end of an incomplete copy.
            assert_eq!(paste.events()[2], "vm hears the end");
        }
        for (line, reason) in [
            (Line::End, "this cannot be stored in the VM"),
            (Line::Late, "it takes too long to copy this into the VM"),
        ] {
            let mut paste = Paste::new("hello");
            let text = message(paste.vm([line]).react([copied(&[("x", 9)])]));
            assert!(text.contains(reason), "{text}");
        }
    }

    /// Like the real one, for files with these paths
    fn lines(paths: &[&str], open: Line, end: Option<Line>) -> Vec<Line> {
        let paths = paths.iter().map(|path| (*path).to_owned());
        let files = say(&Message::Files(paths.collect()));
        let lines = [files, reading("secret-name"), open];
        lines.into_iter().chain(end).collect()
    }

    fn open(paths: &[&str]) -> Line {
        let files = paths.iter().map(|path| OpenFile {
            path: (*path).to_owned(),
            size: 1_234_567,
        });
        say(&Message::Open(files.collect()))
    }

    #[test]
    fn files_that_the_vm_can_read_need_no_question() {
        let mut paste = Paste::new("x");
        let paths = ["/shared/a", "/shared/b"];
        let copy = lines(&paths, open(&paths), Some(copied(&[("x", 1)])));
        let reaction = paste.vm([ok()]).react(copy);
        assert_eq!(reaction, Reaction::Paste("/tmp/pasted/1/x ".to_owned()));
        // Once for the paths, and once for the open files
        assert_eq!(paste.events()[1..3], ["copy hears copy"; 2]);
    }

    #[test]
    fn other_files_need_an_answer() {
        const EXPIRED: &str = "nothing was pasted, because nobody has answered";
        // The second one also has another path by now.
        for (files, paths, title) in [
            (&["/else/a"][..], &["/else/a"][..], "this file"),
            (&["/shared/a"], &["/else/a"], "this file"),
            (
                &["/shared/a", "/else/b"],
                &["/shared/a", "/else/b"],
                "these 2 files",
            ),
        ] {
            for (reply, expected) in [
                (
                    Reply::Chosen('y'),
                    Reaction::Paste("/tmp/pasted/1/x ".to_owned()),
                ),
                (Reply::Declined, Reaction::Cancel),
                (Reply::Expired, refusal(EXPIRED)),
                (Reply::Impossible, refusal(CANNOT_ASK)),
                (Reply::Stopped, Reaction::Stop),
            ] {
                let mut paste = Paste::new("x");
                let mut user = Asked::new(true, Some(reply));
                let copy = lines(files, open(paths), Some(copied(&[("x", 1)])));
                let reaction = paste.vm([ok()]).react_with(copy, &mut user);
                assert_eq!(reaction, expected);
                // Nothing is read without a "yes", which is the second answer to the program.
                let events = paste.events();
                let answers = events.iter().filter(|event| *event == "copy hears copy");
                let is_chosen = matches!(reply, Reply::Chosen(_));
                assert_eq!(answers.count(), 1 + usize::from(is_chosen));
                if is_chosen {
                    // The time for the answer does not count.
                    let deadline = paste.log.borrow().deadlines[3];
                    assert!(deadline >= user.answered.unwrap() + COPY_TIMEOUT);
                }

                let [dialog] = user.dialogs.as_slice() else {
                    panic!("{:?}", user.dialogs);
                };
                assert_eq!(dialog.title, format!("Paste {title} into the VM?"));
                assert_eq!(dialog.delay, Duration::from_secs(7));
                let subjects = dialog.subjects.iter();
                let subjects: Vec<_> = subjects
                    .map(|subject| (subject.name.as_str(), subject.details.as_str()))
                    .collect();
                let expected: Vec<_> = paths.iter().map(|&path| (path, "1.2 MB")).collect();
                assert_eq!(subjects, expected);
            }
        }
    }

    #[test]
    fn a_file_has_a_name_once_the_user_has_agreed() {
        let refused = refused(Some("secret-name"), "cannot be read");
        let copy = lines(&["/else/a"], open(&["/else/a"]), Some(refused));
        let mut user = Asked::new(true, Some(Reply::Chosen('y')));
        let text = message(Paste::new("").react_with(copy, &mut user));
        assert!(text.contains("secret-name cannot be read"), "{text}");
    }

    #[test]
    fn the_vm_learns_nothing_about_other_files() {
        let react = |paths: &[&str], line, is_possible| {
            let mut user = Asked::new(is_possible, None);
            let copy = lines(paths, line, None);
            message(Paste::new("").react_with(copy, &mut user))
        };
        let missing = || refused(Some("secret-name"), "cannot be read");
        let folder = || refused(Some("secret-name"), "is a folder");
        for paths in [&["/else/a"][..], &["/shared/a", "/else/a"]] {
            let text = react(paths, missing(), true);
            assert!(text.contains("this cannot be pasted"), "{text}");
            assert_eq!(text, react(paths, folder(), true));
            let late = react(paths, Line::Late, true);
            assert!(late.contains("this cannot be read yet"), "{late}");
            let hopeless = react(paths, missing(), false);
            assert!(hopeless.contains("cannot show a dialog"), "{hopeless}");
        }
        let text = react(&["/shared/a"], folder(), false);
        assert!(text.contains("secret-name is a folder"), "{text}");
    }

    #[test]
    fn sizes() {
        for (bytes, expected) in [
            (0, "0 bytes"),
            (1, "1 byte"),
            (999, "999 bytes"),
            (1_000, "1.0 kB"),
            (1_299_999, "1.2 MB"),
        ] {
            assert_eq!(size(bytes), expected);
        }
    }

    #[test]
    fn messages_take_the_place_of_the_path() {
        let react = |line| Paste::new("").react([line]);
        let file = refused(Some("x'; touch y; echo '\n"), "is a folder");
        let message = "'[hotdesk: x___touch_y__echo___ is a folder]' ";
        assert_eq!(react(file), Reaction::Paste(message.to_owned()));
        let image = refused(None, "the image cannot be read");
        assert_eq!(react(image), refusal("the image cannot be read"));
    }

    #[test]
    fn a_program_that_cannot_be_protected() {
        let text = message(Paste::new("").react([say(&Message::Found), Line::End]));
        assert!(text.contains("cannot be read safely"), "{text}");
    }

    #[test]
    fn nothing_waits_forever() {
        let start = Instant::now();
        let mut paste = Paste::new("image");
        assert_eq!(paste.react([Line::Late]), Reaction::PassOn);
        let text = message(paste.react([reading("big.pdf"), Line::Late]));
        assert!(text.contains("big.pdf is not ready"), "{text}");
        // Not again for each line
        let deadlines = std::mem::take(&mut paste.log.borrow_mut().deadlines);
        assert_eq!(deadlines[1], deadlines[2]);

        paste.vm([ok(), ok(), Line::End]).react(image());
        paste.react([done(Outcome::Nothing)]);
        let end = Instant::now();
        let limits = [COPY_TIMEOUT, SEND_TIMEOUT, SEND_TIMEOUT, SEND_TIMEOUT];
        let others = paste.log.borrow().deadlines.clone();
        let all = deadlines.iter().zip([COPY_TIMEOUT; 3]);
        for (deadline, limit) in all.chain(others.iter().zip(limits)) {
            assert!((start + limit..=end + limit).contains(deadline));
        }
    }
}

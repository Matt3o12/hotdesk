//! What happens on Ctrl+V: copies what is in the clipboard, and gives it to the VM.

use std::{
    ffi::OsString,
    fmt::Write,
    fs::{self, File},
    io::{self, Read, Write as _},
    os::unix::process::CommandExt,
    path::PathBuf,
    process::{Child, ChildStdin, ChildStdout, Command, Stdio},
    sync::mpsc::{Sender, channel},
    thread::spawn,
    time::{Duration, Instant},
};

use anyhow::{Context, Result};
use hotdesk_clipboard::{CONTENT, COPY, Copied, Message, Outcome};

use crate::{
    Setup,
    name::{quoted, safe},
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

/// More than a program sends as an answer
const MAX_ANSWER: usize = 1 << 20;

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

pub struct Delivery {
    setup: Setup,
    count: usize,
    /// macOS may still ask the user about it, and the answer would not count if it was gone.
    late: Option<Job>,
    /// Images that may still be in the VM. These programs end when they are deleted.
    offers: Vec<Job>,
}

impl Delivery {
    pub fn new(setup: Setup) -> Self {
        Self {
            setup,
            count: 0,
            late: None,
            offers: Vec::new(),
        }
    }

    pub fn react(&mut self, wait: &mut impl FnMut(&ChildStdout, Instant) -> Wait) -> Reaction {
        self.late = None;
        self.count += 1;
        if let Some(reaction) = self.withdraw(wait) {
            return reaction;
        }
        // Without a copy, this is like a key that hotdesk does not know.
        self.deliver(wait).unwrap_or(Reaction::PassOn)
    }

    /// Deletes earlier images in the VM, because the program would take them for what is in the clipboard now.
    fn withdraw(
        &mut self,
        wait: &mut impl FnMut(&ChildStdout, Instant) -> Wait,
    ) -> Option<Reaction> {
        self.offers.iter_mut().for_each(Job::close_input);
        let deadline = Instant::now() + SEND_TIMEOUT;
        while let Some(offer) = self.offers.last_mut() {
            match offer.line(deadline, wait) {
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

    fn deliver(
        &mut self,
        wait: &mut impl FnMut(&ChildStdout, Instant) -> Wait,
    ) -> Result<Reaction> {
        let folder = self.setup.folder.join(self.count.to_string());
        fs::create_dir_all(&folder)?;
        let mut command = Command::new(&self.setup.clipboard);
        command.arg(&folder);
        let mut job = Job::start(command, None, Some(folder.clone()))?;

        let deadline = Instant::now() + COPY_TIMEOUT;
        let mut reading = None;
        let mut is_converting = false;
        let mut is_found = false;
        let outcome = loop {
            match job.line(deadline, wait) {
                Line::Text(line) => match serde_json::from_slice(&line)? {
                    Message::Found => is_found = true,
                    Message::Reading(name) => reading = Some(name),
                    Message::Files(files) => {
                        let files: Vec<_> = files.into_iter().map(PathBuf::from).collect();
                        if !(self.setup.may_copy)(&files) {
                            // The VM does not get the name either.
                            return Ok(refusal(
                                "only files from folders that the VM can read can be pasted",
                            ));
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
            Outcome::Refused { name, reason } => Ok(refusal(&match name {
                Some(name) => format!("{} {reason}", safe(&name)),
                None => reason,
            })),
            Outcome::Image(kind) => self.send_image(content()?, kind.name(), wait),
            Outcome::Files(files) => self.send_files(content()?, &files, wait),
        }
    }

    fn send_image(
        &mut self,
        image: File,
        kind: &str,
        wait: &mut impl FnMut(&ChildStdout, Instant) -> Wait,
    ) -> Result<Reaction> {
        let script = offer(self.count, kind, image.metadata()?.len());
        let mut job = Job::start((self.setup.run)(&script), Some(image), None)?;
        let reaction = match job.line(Instant::now() + SEND_TIMEOUT, wait) {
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
        wait: &mut impl FnMut(&ChildStdout, Instant) -> Wait,
    ) -> Result<Reaction> {
        let (script, paths) = store(self.count, files);
        let mut job = Job::start((self.setup.run)(&script), Some(content), None)?;
        job.close_input();
        Ok(match job.line(Instant::now() + SEND_TIMEOUT, wait) {
            Line::Text(_) => Reaction::Paste(paths),
            Line::End => refusal("this cannot be stored in the VM. Maybe its disk is full"),
            Line::Late => refusal("it takes too long to copy this into the VM"),
            Line::Cancel => Reaction::Cancel,
            Line::Stop => Reaction::Stop,
        })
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

enum Line {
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

/// A program whose output matters. Dropping this ends it, without waiting.
struct Job {
    /// Always there until this is dropped
    child: Option<Child>,
    output: Option<ChildStdout>,
    text: Vec<u8>,
    /// For [`Job::say`]
    stdin: Option<ChildStdin>,
    /// Another thread writes the content, and closes the input when this is gone.
    content: Option<Sender<()>>,
    /// Deleted at the end
    folder: Option<PathBuf>,
}

impl Job {
    /// The input stays open, after the content if there is one.
    fn start(mut command: Command, content: Option<File>, folder: Option<PathBuf>) -> Result<Self> {
        let mut child = command
            // Signals of the terminal should not reach it.
            .process_group(0)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .inspect_err(|_| {
                let _ = folder.as_ref().map(fs::remove_dir_all);
            })?;
        let mut job = Self {
            output: child.stdout.take(),
            stdin: child.stdin.take(),
            child: Some(child),
            text: Vec::new(),
            content: None,
            folder,
        };
        if let Some(mut content) = content
            && let Some(mut stdin) = job.stdin.take()
        {
            let (sender, is_closed) = channel::<()>();
            job.content = Some(sender);
            spawn(move || {
                // It fails if the program has ended, which shows in its output.
                let _ = io::copy(&mut content, &mut stdin);
                let _ = is_closed.recv();
            });
        }
        Ok(job)
    }

    fn say(&mut self, line: &str) -> Result<()> {
        let stdin = self.stdin.as_mut().context("the input is closed")?;
        Ok(writeln!(stdin, "{line}")?)
    }

    /// After the content, if that is still on its way
    fn close_input(&mut self) {
        self.stdin = None;
        self.content = None;
    }

    /// The program notices this the next time that it says something.
    fn ignore_output(&mut self) {
        self.output = None;
    }

    fn line(
        &mut self,
        deadline: Instant,
        wait: &mut impl FnMut(&ChildStdout, Instant) -> Wait,
    ) -> Line {
        loop {
            // Also while there is always something to read, because the VM must not be able to block the keyboard.
            if Instant::now() >= deadline {
                return Line::Late;
            }
            if let Some(end) = self.text.iter().position(|byte| *byte == b'\n') {
                let rest = self.text.split_off(end + 1);
                return Line::Text(std::mem::replace(&mut self.text, rest));
            }
            let Some(output) = &mut self.output else {
                return Line::End;
            };
            match wait(output, deadline) {
                Wait::Ready => {}
                Wait::Late => return Line::Late,
                Wait::Cancel => return Line::Cancel,
                Wait::Stop => return Line::Stop,
            }
            let mut buffer = [0; 4096];
            match output.read(&mut buffer) {
                Ok(count) if count > 0 && self.text.len() < MAX_ANSWER => {
                    self.text.extend(buffer.iter().take(count));
                }
                _ => return Line::End,
            }
        }
    }
}

impl Drop for Job {
    fn drop(&mut self) {
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            // Even a killed program can take a while if it waits for a file from the network.
            spawn(move || child.wait());
        }
        if let Some(folder) = &self.folder {
            let _ = fs::remove_dir_all(folder);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustix::event::{PollFd, PollFlags, Timespec, poll};
    use std::{fs::Permissions, os::unix::fs::PermissionsExt};
    use tempfile::TempDir;

    fn wait(output: &ChildStdout, deadline: Instant) -> Wait {
        let left = deadline.saturating_duration_since(Instant::now());
        let left = Timespec::try_from(left).unwrap();
        match poll(&mut [PollFd::new(output, PollFlags::IN)], Some(&left)) {
            Ok(0) => Wait::Late,
            _ => Wait::Ready,
        }
    }

    /// A script stands for the program that reads the clipboard. The "VM" is this computer, with another folder for
    /// what it gets.
    struct Fake {
        folder: TempDir,
        delivery: Delivery,
    }

    impl Fake {
        /// `change` is for the scripts in the VM.
        fn new(change: impl Fn(String) -> String + Send + 'static) -> Self {
            let folder = TempDir::new().unwrap();
            let root = folder.path().join("vm").display().to_string();
            let delivery = Delivery::new(Setup {
                clipboard: folder.path().join("clipboard"),
                folder: folder.path().join("copies"),
                may_copy: Box::new(|files| files.iter().all(|file| file.starts_with("/shared"))),
                run: Box::new(move |script| {
                    let script = script
                        .to_str()
                        .unwrap()
                        .replace("/tmp/", &format!("{root}/"));
                    // This option is only known to Linux.
                    let script = change(script.replace("stat -c %s", "wc -c <"));
                    let mut command = Command::new("sh");
                    command.arg("-c").arg(script);
                    command
                }),
            });
            Self { folder, delivery }
        }

        fn react(&mut self, clipboard: &str) -> Reaction {
            self.react_with(clipboard, &mut wait)
        }

        fn react_with(
            &mut self,
            clipboard: &str,
            wait: &mut impl FnMut(&ChildStdout, Instant) -> Wait,
        ) -> Reaction {
            let program = self.folder.path().join("clipboard");
            fs::write(&program, format!("#!/bin/sh\n{clipboard}\n")).unwrap();
            fs::set_permissions(&program, Permissions::from_mode(0o700)).unwrap();
            let reaction = self.delivery.react(wait);
            let copies = fs::read_dir(self.folder.path().join("copies"));
            let left = copies.map_or(0, Iterator::count);
            assert_eq!(left, usize::from(self.delivery.late.is_some()));
            reaction
        }

        /// Everything that programs in the VM could take for an image
        fn images(&self) -> Vec<String> {
            let images = fs::read_dir(self.folder.path().join("vm/.hotdesk-clipboard"));
            let names = images.into_iter().flatten().map(|image| {
                let name = image.unwrap().file_name();
                name.into_string().unwrap()
            });
            names.collect()
        }
    }

    fn react(clipboard: &str) -> (Reaction, TempDir) {
        let mut fake = Fake::new(|script| script);
        let reaction = fake.react(clipboard);
        (reaction, fake.folder)
    }

    const NOTHING: &str = r#"echo '{"done":"nothing"}'"#;

    fn done(content: &str, outcome: &str) -> String {
        format!("printf '{content}' > \"$1/content\"; echo '{{\"done\":{outcome}}}'")
    }

    #[test]
    fn text_or_a_broken_program_changes_nothing() {
        for script in [
            &done("", "\"nothing\""),
            "exit 1",
            "echo surprise",
            "echo '{\"done\":\"nothing\"}'",
            "echo '\"found\"'; echo '{\"done\":\"nothing\"}'",
        ] {
            assert_eq!(react(script).0, Reaction::PassOn, "{script}");
        }
    }

    #[test]
    fn an_image_is_there_before_the_key_and_gone_before_the_next() {
        let mut fake = Fake::new(|script| script);
        let image = done("image", "{\"image\":\"jpeg\"}");
        assert_eq!(fake.react(&image), Reaction::PassOn);
        assert_eq!(fake.images(), ["1.jpeg"]);
        let path = fake.folder.path().join("vm/.hotdesk-clipboard/1.jpeg");
        assert_eq!(fs::read(path).unwrap(), b"image");
        assert_eq!(fake.react(&image), Reaction::PassOn);
        assert_eq!(fake.images(), ["2.jpeg"]);
        assert_eq!(fake.react(NOTHING), Reaction::PassOn);
        assert_eq!(fake.images(), [""; 0]);
    }

    #[test]
    fn a_slow_vm_does_not_keep_an_image() {
        let mut fake = Fake::new(|script| script.replace("&& mv", "&& sleep 7 && mv"));
        let image = done("image", "{\"image\":\"jpeg\"}");
        let Reaction::Paste(message) = fake.react(&image) else {
            panic!("no message");
        };
        assert!(message.contains("too long"), "{message}");
        // Now, the image gets its name, and is deleted at once.
        assert_eq!(fake.react(NOTHING), Reaction::PassOn);
        assert_eq!(fake.images(), [""; 0]);
    }

    #[test]
    fn an_image_is_deleted_if_the_connection_ends() {
        let mut fake = Fake::new(|script| format!("({script}); true"));
        // Only the connection is killed, not the script.
        fake.react(&done("image", "{\"image\":\"jpeg\"}"));
        drop(std::mem::replace(
            &mut fake.delivery,
            Fake::new(|script| script).delivery,
        ));
        let end = Instant::now() + Duration::from_secs(2);
        while !fake.images().is_empty() && Instant::now() < end {
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(fake.images(), [""; 0]);
    }

    #[test]
    fn a_vm_that_talks_without_an_end() {
        let mut fake = Fake::new(|script| script.replace("&& mv", "&& yes && mv"));
        let image = done("image", "{\"image\":\"jpeg\"}");
        assert_eq!(fake.react(&image), Reaction::PassOn);
        let start = Instant::now();
        // Without a limit in the code, this test would have no end either.
        let mut limited = |output: &ChildStdout, deadline| {
            if start.elapsed() > SEND_TIMEOUT * 2 {
                return Wait::Stop;
            }
            wait(output, deadline)
        };
        let Reaction::Paste(message) = fake.react_with(NOTHING, &mut limited) else {
            panic!("no message");
        };
        assert!(message.contains("does not delete the image"), "{message}");
    }

    #[test]
    fn half_an_image_is_never_there() {
        let mut fake = Fake::new(|script| script.replace("head -c 5", "head -c 3"));
        let reaction = fake.react(&done("image", "{\"image\":\"jpeg\"}"));
        let message = "'[hotdesk: the image cannot be stored in the VM]' ";
        assert_eq!(reaction, Reaction::Paste(message.to_owned()));
        assert_eq!(fake.images(), [""; 0]);
    }

    #[test]
    fn ctrl_c_ends_it() {
        let mut fake = Fake::new(|script| script);
        let reaction = fake.react_with("sleep 100", &mut |_, _| Wait::Cancel);
        assert_eq!(reaction, Reaction::Cancel);
        assert!(fake.delivery.late.is_none());
    }

    #[test]
    fn work_ends_but_a_question_stays() {
        let mut fake = Fake::new(|script| script);
        let slow = r#"echo '{"reading":"x"}'; echo '"converting"'; sleep 100"#;
        let Reaction::Paste(message) = fake.react(slow) else {
            panic!("no message");
        };
        assert!(message.contains("too long to convert"), "{message}");
        assert!(fake.delivery.late.is_none());
        // Later, it cannot go on with work either.
        let program = r#"sleep 3.5; echo '"converting"' && touch "$0.worked""#;
        assert_eq!(fake.react(program), Reaction::PassOn);
        assert!(fake.delivery.late.is_some());
        std::thread::sleep(Duration::from_secs(1));
        assert!(!fake.folder.path().join("clipboard.worked").exists());
    }

    #[test]
    fn files() {
        let one = r#"{"files":[{"name":"a b\u001b.pdf","size":5}]}"#;
        let (reaction, folder) = react(&done("hello", one));
        let path = "/tmp/pasted/1/a_b_.pdf ";
        assert_eq!(reaction, Reaction::Paste(path.to_owned()));
        let content = fs::read(folder.path().join("vm/pasted/1/a_b_.pdf"));
        assert_eq!(content.unwrap(), b"hello");

        let two = r#"{"files":[{"name":"x","size":2},{"name":"x","size":3}]}"#;
        let (reaction, folder) = react(&done("hello", two));
        let paths = "/tmp/pasted/1-1/x /tmp/pasted/1-2/x ";
        assert_eq!(reaction, Reaction::Paste(paths.to_owned()));
        let read = |path| fs::read(folder.path().join("vm/pasted").join(path)).unwrap();
        assert_eq!(
            (read("1-1/x"), read("1-2/x")),
            (b"he".into(), b"llo".into())
        );
    }

    #[test]
    fn only_files_that_the_vm_may_have_are_copied() {
        let mut fake = Fake::new(|script| script);
        let program = |files: &str| {
            format!(
                r#"echo '{{"files":{files}}}'; read line; echo "$line" > "$0.line"
                printf x > "$1/content"; echo '{{"done":{{"files":[{{"name":"x","size":1}}]}}}}'"#
            )
        };
        let line = fake.folder.path().join("clipboard.line");
        let reaction = fake.react(&program(r#"["/shared/a","/shared/b"]"#));
        assert_eq!(reaction, Reaction::Paste("/tmp/pasted/1/x ".to_owned()));
        assert_eq!(fs::read_to_string(&line).unwrap(), "copy\n");

        fs::remove_file(&line).unwrap();
        let Reaction::Paste(message) = fake.react(&program(r#"["/shared/a","/else/b"]"#)) else {
            panic!("no message");
        };
        assert!(message.contains("only files from folders"), "{message}");
        assert!(!line.exists());
        assert!(!fake.folder.path().join("vm/pasted/2").exists());
    }

    #[test]
    fn messages_take_the_place_of_the_path() {
        let refused = r#"{"refused":{"name":"x'; touch y; echo '\\n","reason":"is a folder"}}"#;
        let refused = format!("cat << 'END'\n{{\"done\":{refused}}}\nEND").replace("\\\\", "\\");
        let message = "'[hotdesk: x___touch_y__echo___ is a folder]' ";
        assert_eq!(react(&refused).0, Reaction::Paste(message.to_owned()));

        // The copy is not complete.
        let short = r#"{"files":[{"name":"x","size":9}]}"#;
        let Reaction::Paste(message) = react(&done("hello", short)).0 else {
            panic!("no message");
        };
        assert!(message.contains("cannot be stored"), "{message}");
    }

    #[test]
    fn a_program_that_cannot_be_protected() {
        let Reaction::Paste(message) = react("echo '\"found\"'; exit 71").0 else {
            panic!("no message");
        };
        assert!(message.contains("cannot be read safely"), "{message}");
    }

    #[test]
    fn nothing_waits_forever() {
        assert_eq!(react("sleep 100").0, Reaction::PassOn);
        let reading = r#"echo '{"reading":"big.pdf"}'; sleep 100"#;
        let Reaction::Paste(message) = react(reading).0 else {
            panic!("no message");
        };
        assert!(message.contains("big.pdf is not ready"), "{message}");
    }
}

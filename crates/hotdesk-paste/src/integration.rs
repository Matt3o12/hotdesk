//! Runs real programs, because these tests are about processes and pipes. The scripts for the VM do not run here, the
//! end-to-end tests have them. Needs `sh`, `cat`, `echo`, `sleep`, `tr` and `yes`.

use std::{
    fs::{self, File},
    os::fd::BorrowedFd,
    path::Path,
    process::Command,
    thread::sleep,
    time::{Duration, Instant},
};

use hotdesk_input::{Wait, Waiter};
use rustix::event::{PollFd, PollFlags, Timespec, poll};
use tempfile::TempDir;

use crate::{
    delivery::{Job, Line, Programs},
    process::{Process, Processes},
};

/// Much more than anything here needs
const LONG: Duration = Duration::from_secs(20);

/// Nobody does anything in the meantime.
struct Patient;

impl Waiter for Patient {
    fn wait(&mut self, output: BorrowedFd, deadline: Instant) -> Wait {
        let left = deadline.saturating_duration_since(Instant::now());
        let left = Timespec::try_from(left).unwrap();
        match poll(&mut [PollFd::new(&output, PollFlags::IN)], Some(&left)) {
            Ok(0) => Wait::Late,
            _ => Wait::Ready,
        }
    }
}

/// Always has this answer.
struct Always(Wait);

impl Waiter for Always {
    fn wait(&mut self, _: BorrowedFd, _: Instant) -> Wait {
        self.0
    }
}

fn sh(script: &str, arguments: &[&Path]) -> Command {
    let mut command = Command::new("sh");
    command.args(["-c", script, "sh"]).args(arguments);
    command
}

fn start(script: &str, arguments: &[&Path]) -> Process {
    Process::start(sh(script, arguments), None, None).unwrap()
}

fn line(job: &mut Process) -> Line {
    job.line(Instant::now() + LONG, &mut Patient)
}

fn text(line: &str) -> Line {
    Line::Text(line.into())
}

fn wait_until(condition: impl Fn() -> bool) {
    let end = Instant::now() + LONG;
    while !condition() {
        assert!(Instant::now() < end, "it takes too long");
        sleep(Duration::from_millis(5));
    }
}

#[test]
fn a_program_hears_and_says_lines() {
    let mut job = start("read -r line; printf 'a\n%s\nrest' \"$line\"", &[]);
    job.say("b  c").unwrap();
    assert_eq!(line(&mut job), text("a\n"));
    assert_eq!(line(&mut job), text("b  c\n"));
    // Half a line does not count.
    assert_eq!(line(&mut job), Line::End);
}

#[test]
fn nobody_waits_longer_than_until_the_deadline() {
    let mut silent = start("exec sleep 100", &[]);
    let soon = Instant::now() + Duration::from_millis(100);
    assert_eq!(silent.line(soon, &mut Patient), Line::Late);
    // Also if there is always something to read
    let mut endless = start("exec yes", &[]);
    let late = Instant::now();
    let line = endless.line(late, &mut Always(Wait::Ready));
    assert_eq!(line, Line::Late);
}

#[test]
fn a_line_without_an_end_is_no_answer() {
    let mut job = start("yes | tr -d '\\n'", &[]);
    let deadline = Instant::now() + LONG * 3;
    assert_eq!(job.line(deadline, &mut Patient), Line::End);
}

#[test]
fn the_user_can_interrupt_a_program() {
    let mut job = start("exec sleep 100", &[]);
    for (wait, expected) in [(Wait::Cancel, Line::Cancel), (Wait::Stop, Line::Stop)] {
        let line = job.line(Instant::now() + LONG, &mut Always(wait));
        assert_eq!(line, expected);
    }
}

#[test]
fn a_program_that_is_ignored_cannot_go_on_with_work() {
    let folder = TempDir::new().unwrap();
    let [worked, ended] = ["worked", "ended"].map(|name| folder.path().join(name));
    let script = "(read -r _; echo converting && : > \"$1\"); : > \"$2\"";
    let mut job = start(script, &[&worked, &ended]);
    job.ignore_output();
    job.close_input();
    wait_until(|| ended.exists());
    assert!(!worked.exists());
}

#[test]
fn a_program_ends_when_nobody_needs_it() {
    let mut job = start("echo $$; exec sleep 100", &[]);
    let Line::Text(id) = line(&mut job) else {
        panic!("it has no number");
    };
    let id = String::from_utf8(id).unwrap();
    // This signal only asks whether the process is there.
    let is_there = || {
        let output = sh("kill -0 \"$1\"", &[Path::new(id.trim())]).output();
        output.unwrap().status.success()
    };
    assert!(is_there());
    drop(job);
    wait_until(|| !is_there());
}

#[test]
fn a_copy_is_gone_with_its_program() {
    let folder = TempDir::new().unwrap();
    let copy = |program: &str| {
        let copy = folder.path().join("copy");
        fs::create_dir(&copy).unwrap();
        let programs = Processes {
            clipboard: program.into(),
            run: Box::new(|_| unreachable!("this is not for the VM")),
        };
        (programs.copy(copy.clone()), copy)
    };
    let (job, path) = copy("echo");
    let mut job = job.unwrap();
    // The program gets the folder.
    assert_eq!(line(&mut job), text(&format!("{}\n", path.display())));
    assert!(path.exists());
    drop(job);
    assert!(!path.exists());
    let (job, path) = copy("/missing/program");
    assert!(job.is_err() && !path.exists());
}

#[test]
fn a_script_gets_the_content_and_then_the_end() {
    let folder = TempDir::new().unwrap();
    let file = folder.path().join("content");
    fs::write(&file, "content\n").unwrap();
    let programs = Processes {
        clipboard: "/missing/program".into(),
        run: Box::new(|script| Command::new(script)),
    };
    let content = File::open(file).unwrap();
    let mut job = programs.send("cat".as_ref(), content).unwrap();
    assert_eq!(line(&mut job), text("content\n"));
    // The input stays open until somebody closes it.
    let soon = Instant::now() + Duration::from_millis(50);
    assert_eq!(job.line(soon, &mut Patient), Line::Late);
    job.close_input();
    assert_eq!(line(&mut job), Line::End);
}

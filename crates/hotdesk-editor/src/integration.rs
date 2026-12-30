//! Tests with real programs and connections. There is no terminal, so nothing here can use the user's.

use std::{
    fs::{self, read_dir},
    io::{Read, Write, pipe},
    os::unix::net::{UnixListener, UnixStream},
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering::Relaxed},
        mpsc::{Receiver, channel},
    },
    thread::spawn,
    time::{Duration, Instant},
};

use hotdesk_dialog::{Dialog, Reply};
use hotdesk_editor_request::{Answer, Request, WRITTEN};
use hotdesk_input::Screen;
use tempfile::TempDir;

use crate::{
    choice::Chooser,
    editor::{Ended, run},
    requests::{Desk, Job, listen},
};

#[test]
fn the_path_is_never_a_part_of_the_command() {
    let folder = tempfile::tempdir().unwrap();
    let empty = folder.path().join("empty");
    fs::create_dir(&empty).unwrap();
    let file = folder
        .path()
        .join("$(touch bad) '\"; touch bad; `touch bad` -u");
    let command = "printf %s:%s: \"$PWD\" 'an option' > ../seen; printf '%s\\n' >> ../seen";
    assert_eq!(run(command, &file, &empty), Ended::Success);
    let seen = fs::read_to_string(folder.path().join("seen")).unwrap();
    let (start, path) = seen.split_once(":an option:").unwrap();
    assert!(start.ends_with("/empty"), "{start}");
    assert_eq!(path.trim_end(), file.to_str().unwrap());
    assert_eq!(read_dir(&empty).unwrap().count(), 0);
}

#[test]
fn how_an_editor_ends() {
    let folder = tempfile::tempdir().unwrap();
    for (command, expected) in [
        ("true", Ended::Success),
        ("exit 0;", Ended::Success),
        ("false", Ended::Failed),
        ("kill -HUP $$;", Ended::Failed),
        ("hotdesk-no-such-editor --wait", Ended::Missing),
        ("no quote'", Ended::Failed),
    ] {
        let ended = run(command, &folder.path().join("a"), folder.path());
        assert_eq!(ended, expected, "{command}");
    }
}

/// Agrees to everything.
struct Yes;

impl Screen for Yes {
    fn lend(&mut self, _: Option<&Dialog>, agreed: char, run: &mut dyn FnMut()) -> Reply {
        run();
        Reply::Chosen(agreed)
    }
}

struct Host {
    folder: TempDir,
    desk: Arc<Desk>,
    in_use: Arc<AtomicBool>,
    jobs: Receiver<Job>,
}

impl Host {
    fn new() -> Self {
        let folder = tempfile::tempdir().unwrap();
        let listener = UnixListener::bind(folder.path().join("socket")).unwrap();
        let in_use = Arc::new(AtomicBool::new(false));
        let desk = Arc::new(Desk::new(folder.path().join("copies"), Arc::clone(&in_use)));
        let (sender, jobs) = channel();
        let (mut arrived, arrive) = pipe().unwrap();
        let for_thread = Arc::clone(&desk);
        spawn(move || listen(&for_thread, &listener, &sender, &arrive));
        spawn(move || arrived.read_to_end(&mut Vec::new()));
        Self {
            folder,
            desk,
            in_use,
            jobs,
        }
    }

    fn connect(&self) -> UnixStream {
        UnixStream::connect(self.folder.path().join("socket")).unwrap()
    }

    /// What the VM asks, and the first answer
    fn request(&self, size: u64) -> (UnixStream, Answer) {
        let mut vm = self.connect();
        let path = PathBuf::from("/a/b.txt");
        let size = Some(size);
        Request { path, size }.write(&mut vm).unwrap();
        let answer = Answer::read(&mut vm).unwrap();
        (vm, answer)
    }

    /// The user writes this into the next file.
    fn edit(&self, content: &str) {
        self.edit_until(content, Ended::Success);
    }

    fn edit_until(&self, content: &str, ended: Ended) {
        let job = self.jobs.recv_timeout(Duration::from_secs(10)).unwrap();
        let (jobs, waiting) = channel();
        jobs.send(job).unwrap();
        let mut run = |file: &Path, _: &Path| {
            fs::write(file, content).unwrap();
            ended
        };
        Chooser::new(None, Duration::ZERO).react(&waiting, &mut Yes, None, &mut run);
    }

    fn copies(&self) -> usize {
        read_dir(self.folder.path().join("copies")).map_or(0, Iterator::count)
    }
}

#[test]
fn changes_reach_the_vm() {
    let host = Host::new();
    for _ in 0..2 {
        let (mut vm, answer) = host.request(3);
        assert_eq!(answer, Answer::Send);
        vm.write_all(b"old").unwrap();
        host.edit("new");
        let answer = Answer::read(&mut vm).unwrap();
        assert_eq!(answer, Answer::Changed(b"new".to_vec()));
        // Until then, it could be the only version.
        assert_eq!(host.copies(), 1);
        vm.write_all(&[WRITTEN]).unwrap();
        host.desk.wait();
        assert_eq!((host.copies(), host.desk.kept().len()), (0, 0));
    }
}

#[test]
fn changes_that_the_vm_does_not_take_are_kept() {
    let host = Host::new();
    let (mut vm, _) = host.request(3);
    vm.write_all(b"old").unwrap();
    let job = host.jobs.recv_timeout(Duration::from_secs(10)).unwrap();
    // The session ends while the editor is open.
    drop(vm);
    let copy = crate::copy::Copy::new(&job.folder, &job.path, None, Some(b"new")).unwrap();
    let answer = (Answer::Changed(b"new".to_vec()), Some(copy));
    job.answer.send(answer).unwrap();
    host.desk.wait();
    let kept = host.desk.kept();
    assert_eq!(kept.len(), 1);
    assert_eq!(fs::read(&kept[0]).unwrap(), b"new");
}

#[test]
fn changes_are_kept_if_the_editor_fails() {
    let host = Host::new();
    for (content, kept) in [("new", 1), ("old", 0)] {
        let (mut vm, _) = host.request(3);
        vm.write_all(b"old").unwrap();
        host.edit_until(content, Ended::Failed);
        assert_eq!(Answer::read(&mut vm).unwrap(), Answer::Failed);
        host.desk.wait();
        let files = host.desk.kept();
        assert_eq!(files.len(), kept, "{content}");
        for file in files {
            assert_eq!(fs::read(file).unwrap(), b"new");
        }
    }
    assert_eq!(host.copies(), 1);
}

#[test]
fn a_request_counts_once_all_of_it_is_there() {
    let host = Host::new();
    let (mut vm, _) = host.request(3);
    vm.write_all(b"ol").unwrap();
    let start = Instant::now();
    vm.write_all(b"d").unwrap();
    let job = host.jobs.recv_timeout(Duration::from_secs(10)).unwrap();
    assert!(job.arrived >= start);
}

#[test]
fn only_one_file_at_a_time() {
    let host = Host::new();
    let (mut first, answer) = host.request(1);
    assert_eq!(answer, Answer::Send);
    assert_eq!(host.request(1).1, Answer::Busy);
    first.write_all(b"a").unwrap();
    host.edit("a");
    assert_eq!(Answer::read(&mut first).unwrap(), Answer::Unchanged);
    // For example while the user is asked about something else
    host.in_use.store(true, Relaxed);
    assert_eq!(host.request(1).1, Answer::Busy);
    host.in_use.store(false, Relaxed);
    assert_eq!(host.request(1).1, Answer::Send);
}

#[test]
fn nonsense_and_silence_block_nobody() {
    let host = Host::new();
    let _silent: Vec<_> = (0..5).map(|_| host.connect()).collect();
    let mut nonsense = host.connect();
    let _ = nonsense.write_all(&[0xff; 100]);
    assert!(Answer::read(&mut nonsense).is_err());
    // It promises more than it sends.
    let (mut short, answer) = host.request(1000);
    assert_eq!(answer, Answer::Send);
    short.write_all(b"a").unwrap();
    drop(short);
    host.desk.wait();
    assert_eq!(host.request(1).1, Answer::Send);
    assert!(host.jobs.try_recv().is_err());
}

//! Talks to the editor in the VM.

use std::{
    io::{PipeWriter, Read, Result, Write},
    mem,
    os::unix::net::{UnixListener, UnixStream},
    path::PathBuf,
    sync::{
        Arc, Condvar, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicBool, Ordering::Relaxed},
        mpsc::{Sender, channel},
    },
    thread::{sleep, spawn},
    time::{Duration, Instant},
};

use hotdesk_editor_request::{Answer, Request, WRITTEN, read_content};
use tracing::info;

use crate::copy::Copy;

/// How long the VM may take for a whole request, and for each part of the end
const VM_LIMIT: Duration = Duration::from_secs(10);

/// How long the end of a session waits for changes that are on their way
const END_LIMIT: Duration = Duration::from_secs(3);

/// A program can open the next file right after the last one, when that is not quite over here.
const HANDOVER: Duration = Duration::from_millis(200);

/// How many can talk at the same time. Only one of them can open a file, and the others get to know that.
const MAX_REQUESTS: usize = 16;

/// A file that the user should edit
pub struct Job {
    /// What the VM says about it
    pub path: PathBuf,
    /// None if there is no such file yet
    pub content: Option<Vec<u8>>,
    /// When all of it was there. A program could send the start early, and finish it when the user does not expect it.
    pub arrived: Instant,
    /// For copies
    pub folder: PathBuf,
    /// The copy is there if the user has changed it. It stays unless the VM confirms that it has the changes.
    pub answer: Sender<(Answer, Option<Copy>)>,
}

/// What all requests of a terminal have in common
pub struct Desk {
    folder: PathBuf,
    /// See [`hotdesk_input::Requests`].
    in_use: Arc<AtomicBool>,
    state: Mutex<State>,
    free: Condvar,
}

#[derive(Default)]
struct State {
    /// Somebody edits a file, or it is on its way.
    is_busy: bool,
    /// How many talk to the VM
    requests: usize,
    kept: Vec<PathBuf>,
}

impl Desk {
    pub fn new(folder: PathBuf, in_use: Arc<AtomicBool>) -> Self {
        Self {
            folder,
            in_use,
            state: Mutex::default(),
            free: Condvar::new(),
        }
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Until no file is on its way any more
    pub fn wait(&self) {
        let state = self.state();
        let _ = self
            .free
            .wait_timeout_while(state, END_LIMIT, |state| state.is_busy);
    }

    pub fn kept(&self) -> Vec<PathBuf> {
        mem::take(&mut self.state().kept)
    }

    /// None if somebody already has it
    fn claim(&self) -> Option<Claim<'_>> {
        let end = Instant::now() + HANDOVER;
        loop {
            let mut state = self.state();
            if !state.is_busy && !self.in_use.load(Relaxed) {
                state.is_busy = true;
                return Some(Claim(self));
            }
            drop(state);
            if Instant::now() >= end {
                return None;
            }
            sleep(Duration::from_millis(5));
        }
    }
}

struct Claim<'a>(&'a Desk);

impl Drop for Claim<'_> {
    fn drop(&mut self) {
        self.0.state().is_busy = false;
        self.0.free.notify_all();
    }
}

/// Never returns, but nothing connects to the socket after the end of the session. `arrive` gets a byte for each job.
pub fn listen(desk: &Arc<Desk>, listener: &UnixListener, jobs: &Sender<Job>, arrive: &PipeWriter) {
    loop {
        let Ok((stream, _)) = listener.accept() else {
            // For example too many open files
            sleep(Duration::from_millis(100));
            continue;
        };
        if desk.state().requests >= MAX_REQUESTS {
            continue;
        }
        let Ok(arrive) = arrive.try_clone() else {
            continue;
        };
        desk.state().requests += 1;
        let (desk, jobs) = (Arc::clone(desk), jobs.clone());
        spawn(move || {
            // The VM notices that the connection ends.
            let _ = handle(&desk, stream, &jobs, arrive);
            desk.state().requests -= 1;
        });
    }
}

fn handle(
    desk: &Desk,
    mut stream: UnixStream,
    jobs: &Sender<Job>,
    mut arrive: PipeWriter,
) -> Result<()> {
    stream.set_write_timeout(Some(VM_LIMIT))?;
    let mut limited = Limited::new(&stream)?;
    let Request { path, size } = Request::read(&mut limited)?;
    info!("a program in the VM wants to edit {}", path.display());
    let Some(claim) = desk.claim() else {
        info!("another file is already open");
        return Answer::Busy.write(stream);
    };
    Answer::Send.write(&mut stream)?;
    let content = size.map(|size| read_content(&mut limited, size));
    let content = content.transpose()?;
    let arrived = Instant::now();
    let (answer, answered) = channel();
    let job = Job {
        path,
        content,
        arrived,
        folder: desk.folder.clone(),
        answer,
    };
    let is_sent = jobs.send(job).is_ok() && arrive.write_all(&[0]).is_ok();
    // Nobody can use the terminal.
    let (answer, copy) = is_sent
        .then(|| answered.recv().ok())
        .flatten()
        .unwrap_or((Answer::UseVi, None));
    info!("the editor is over: {}", meaning(&answer));
    let result = send(&mut stream, &answer);
    let is_sent = matches!(answer, Answer::Changed(_)) && result.is_ok();
    match copy {
        Some(copy) if !is_sent => {
            let kept = copy.keep();
            desk.state().kept.push(kept);
        }
        copy => drop(copy),
    }
    // Whoever waits for the end may delete everything else after this.
    drop(claim);
    result
}

/// For the log, which never has the content of a file
fn meaning(answer: &Answer) -> &'static str {
    match answer {
        Answer::Changed(_) => "the user has changed the file",
        Answer::Unchanged => "the user has changed nothing",
        Answer::Declined => "the user did not want to open it",
        Answer::Expired => "the user has not answered",
        Answer::NoEditor => "the editor was not found",
        Answer::UseVi => "the dialog is not possible",
        _ => "the editor has failed",
    }
}

/// Reads until a fixed time, however small the parts are.
struct Limited {
    stream: UnixStream,
    end: Instant,
}

impl Limited {
    fn new(stream: &UnixStream) -> Result<Self> {
        Ok(Self {
            stream: stream.try_clone()?,
            end: Instant::now() + VM_LIMIT,
        })
    }
}

impl Read for Limited {
    fn read(&mut self, buffer: &mut [u8]) -> Result<usize> {
        let left = self.end.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(std::io::ErrorKind::TimedOut.into());
        }
        self.stream.set_read_timeout(Some(left))?;
        self.stream.read(buffer)
    }
}

fn send(stream: &mut UnixStream, answer: &Answer) -> Result<()> {
    answer.write(&mut *stream)?;
    if matches!(answer, Answer::Changed(_)) {
        let mut written = [0];
        Limited::new(stream)?.read_exact(&mut written)?;
        if written != [WRITTEN] {
            return Err(std::io::ErrorKind::InvalidData.into());
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn small_parts_do_not_extend_the_limit() {
        let (mut vm, stream) = UnixStream::pair().unwrap();
        spawn(move || {
            while vm.write_all(b"a").is_ok() {
                sleep(Duration::from_millis(10));
            }
        });
        let end = Instant::now() + Duration::from_millis(200);
        let mut limited = Limited { stream, end };
        assert!(read_content(&mut limited, 1 << 20).is_err());
        assert!(Instant::now() >= end);
    }
}

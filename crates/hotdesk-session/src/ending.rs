//! What happens when the user does not want to wait for the end of a session.

use std::{
    borrow::Cow,
    io::{ErrorKind, Read, Write},
    os::unix::net::UnixStream,
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    thread::{sleep, spawn},
    time::{Duration, Instant},
};

use hotdesk_notice::notice;
use hotdesk_rules::Finish;
use hotdesk_run::VmProcess;
use signal_hook::low_level::emulate_default_handler;

/// When signals count again after the message.
#[derive(Debug, Clone, Copy)]
struct Pause {
    /// The user should have the time to read the message. This is also longer than most keys take until they repeat.
    least: Duration,
    /// One press can cause several signals, and a key can be held. It ends once there was no signal for this long.
    quiet: Duration,
    /// Whatever sends signals all the time still has to be able to force the exit.
    most: Duration,
}

const PAUSE: Pause = Pause {
    least: Duration::from_secs(1),
    quiet: Duration::from_millis(300),
    most: Duration::from_secs(5),
};

/// How long hotdesk may take to stop in an orderly way once the user has insisted on it.
const GRACE: Duration = Duration::from_secs(1);

/// How long a message may take, because nobody may read it.
const MESSAGE: Duration = Duration::from_millis(200);

/// What hotdesk does at the end of a session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Step {
    doing: Cow<'static, str>,
    /// What is lost without the rest of it
    loss: Option<Cow<'static, str>>,
}

impl Step {
    pub const CLEANING_UP: Self = Self {
        doing: Cow::Borrowed("cleaning up"),
        loss: None,
    };

    /// `kept` is what the session saves after this, such as "the caches", if anything. `finishes` is what the VM may have
    /// to finish before that. Nobody knows yet whether there is something.
    pub fn storing(kept: Option<&str>, finishes: &[Finish]) -> Self {
        let mut losses = vec!["what programs have written last may be missing in your folders"];
        losses.extend(finishes.iter().map(|finish| finish.loss));
        let kept = kept.map(lost);
        Self {
            doing: "making sure that your folders contain everything".into(),
            loss: Some(list(kept.as_deref().into_iter().chain(losses)).into()),
        }
    }

    /// `finishes` is what the VM still has to finish.
    pub fn asking(kept: Option<&str>, finishes: &[&Finish]) -> Self {
        let losses = finishes.iter().map(|finish| finish.loss);
        let kept = kept.map(lost);
        let losses = std::iter::once("it is not remembered").chain(losses);
        Self {
            doing: "reading what to remember for the next session".into(),
            loss: Some(list(losses.chain(kept.as_deref())).into()),
        }
    }

    pub fn saving(kept: &str) -> Self {
        Self {
            doing: format!("saving {kept}").into(),
            loss: Some("those that are not saved yet stay as they were before this session".into()),
        }
    }

    /// `others` is what comes after this one.
    pub fn finishing(finish: &Finish, others: &[&Finish], kept: Option<&str>) -> Self {
        let others = others.iter().map(|finish| finish.loss);
        let kept = kept.map(lost);
        let losses = std::iter::once(finish.loss).chain(others);
        Self {
            doing: format!("saving {}", finish.title).into(),
            loss: Some(list(losses.chain(kept.as_deref())).into()),
        }
    }

    fn warning(&self) -> String {
        let loss = self.loss.as_ref().map(|loss| format!(", but then {loss}"));
        format!(
            "still {}. Pressing Ctrl-C again quits at once{}",
            self.doing,
            loss.unwrap_or_default()
        )
    }

    fn farewell(&self) -> String {
        let loss = self.loss.as_ref().map(|loss| format!(". Now {loss}"));
        format!(
            "quitting while still {}{}",
            self.doing,
            loss.unwrap_or_default()
        )
    }
}

fn lost(kept: &str) -> String {
    format!("{kept} of this session are lost")
}

/// Joins sentences.
pub fn list<'a>(parts: impl IntoIterator<Item = &'a str>) -> String {
    let parts: Vec<_> = parts.into_iter().collect();
    match parts.as_slice() {
        [] => String::new(),
        [one] => (*one).to_owned(),
        [one, other] => format!("{one}, and {other}"),
        [first @ .., last] => format!("{}, and {last}", first.join(", ")),
    }
}

/// What the session shares with the thread that waits for the user.
#[derive(Debug)]
pub struct Ending {
    /// Nothing before the end has begun
    step: Mutex<Option<Step>>,
    vm: Mutex<Option<VmProcess>>,
    is_over: AtomicBool,
}

impl Ending {
    pub fn new() -> Self {
        Self {
            step: Mutex::new(None),
            vm: Mutex::new(None),
            is_over: AtomicBool::new(false),
        }
    }

    /// Returns whether this is the first step.
    pub fn set_step(&self, step: Step) -> bool {
        let mut current = self.step.lock().unwrap_or_else(PoisonError::into_inner);
        current.replace(step).is_none()
    }

    pub fn set_vm(&self, vm: VmProcess) {
        *self.vm.lock().unwrap_or_else(PoisonError::into_inner) = Some(vm);
    }

    #[cfg(test)]
    pub fn force(&self) {
        self.is_over.store(true, Ordering::SeqCst);
    }

    #[cfg(test)]
    pub fn has_begun(&self) -> bool {
        self.step.lock().unwrap().is_some()
    }

    pub fn is_over(&self) -> bool {
        self.is_over.load(Ordering::SeqCst)
    }

    pub fn step(&self) -> Step {
        let step = self.step.lock().unwrap_or_else(PoisonError::into_inner);
        step.clone().unwrap_or(Step::CLEANING_UP)
    }

    /// Waits for the user in the background, whatever the rest of hotdesk does. Each signal makes `requests` readable.
    /// The first one only shows a message. After the next one, hotdesk has a moment to stop by itself, for which it is
    /// woken up. Then this ends the process, in case it hangs. `signal` is the last one.
    pub fn watch(
        self: Arc<Self>,
        mut requests: UnixStream,
        mut wake: UnixStream,
        signal: Arc<AtomicUsize>,
    ) {
        spawn(move || {
            if !self.wait_until_over(&mut requests, say, PAUSE) {
                return;
            }
            let _ = wake.write(&[0]);
            sleep(GRACE);
            let step = self.step();
            // Before anything that could fail. The VM also ends with hotdesk, but nobody would say so if the system cannot
            // end it.
            if let Some(vm) = &*self.vm.lock().unwrap_or_else(PoisonError::into_inner)
                && let Err(error) = vm.kill(&|| false)
            {
                say(format!("cannot stop the VM: {error:#}"));
            }
            say(step.farewell());
            let signal = signal.load(Ordering::SeqCst).try_into().unwrap_or_default();
            let _ = emulate_default_handler(signal);
            std::process::abort();
        });
    }

    /// Returns false if there cannot be any more signals.
    fn wait_until_over(
        &self,
        requests: &mut UnixStream,
        say: impl Fn(String),
        pause: Pause,
    ) -> bool {
        // What has ended the session does not count.
        if discard(requests).is_err() || requests.read_exact(&mut [0]).is_err() {
            return false;
        }
        say(self.step().warning());
        if pause.wait(requests).is_err() || requests.read_exact(&mut [0]).is_err() {
            return false;
        }
        self.is_over.store(true, Ordering::SeqCst);
        true
    }
}

impl Pause {
    /// Discards signals until it is over.
    fn wait(self, requests: &mut UnixStream) -> std::io::Result<()> {
        let start = Instant::now();
        let mut last = start;
        loop {
            let end = (start + self.least)
                .max(last + self.quiet)
                .min(start + self.most);
            let rest = end.saturating_duration_since(Instant::now());
            if rest.is_zero() {
                return requests.set_read_timeout(None);
            }
            requests.set_read_timeout(Some(rest))?;
            match requests.read(&mut [0; 64]) {
                Ok(0) => return Err(ErrorKind::UnexpectedEof.into()),
                Ok(_) => last = Instant::now(),
                Err(error)
                    if matches!(
                        error.kind(),
                        ErrorKind::WouldBlock | ErrorKind::TimedOut | ErrorKind::Interrupted
                    ) => {}
                Err(error) => return Err(error),
            }
        }
    }
}

fn discard(requests: &mut UnixStream) -> std::io::Result<()> {
    requests.set_nonblocking(true)?;
    while matches!(requests.read(&mut [0; 64]), Ok(1..)) {}
    requests.set_nonblocking(false)
}

/// Shows a message, but does not wait for long if nobody reads it, or if another thread hangs while it writes one.
fn say(message: String) {
    let work = spawn(|| notice(message));
    let start = Instant::now();
    while !work.is_finished() && start.elapsed() < MESSAGE {
        sleep(Duration::from_millis(1));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc::channel;

    #[test]
    fn repeated_signals_count_once() {
        let (mut requests, mut sender) = UnixStream::pair().unwrap();
        // This one has ended the session.
        sender.write_all(&[0]).unwrap();
        let ending = Arc::new(Ending::new());
        assert!(ending.set_step(Step::storing(None, &[])));
        assert!(!ending.set_step(Step::saving("the caches")));
        let (messages, shown) = channel();
        let work = spawn({
            let ending = Arc::clone(&ending);
            move || {
                let say = |message| messages.send(message).unwrap();
                let pause = Pause {
                    least: Duration::from_millis(300),
                    // A busy computer can stop this test for a while between two signals.
                    quiet: Duration::from_secs(2),
                    most: Duration::from_secs(60),
                };
                ending.wait_until_over(&mut requests, say, pause)
            }
        });
        sleep(Duration::from_millis(100));
        assert!(shown.try_recv().is_err());
        sender.write_all(&[0; 100]).unwrap();
        let message = shown.recv().unwrap();
        assert!(message.starts_with("still saving the caches."), "{message}");
        // A key that is held for longer than the shortest pause
        for _ in 0..30 {
            sender.write_all(&[0; 100]).unwrap();
            sleep(Duration::from_millis(20));
        }
        sleep(Duration::from_millis(500));
        assert!(!ending.is_over());
        // The first one that comes after the pause counts.
        while !work.is_finished() {
            sleep(Duration::from_millis(2500));
            let _ = sender.write(&[0]);
            sleep(Duration::from_millis(100));
        }
        assert!(work.join().unwrap());
        assert!(ending.is_over());
        assert!(shown.try_recv().is_err());
    }

    #[test]
    fn endless_signals_do_not_prevent_the_exit() {
        let (mut requests, mut sender) = UnixStream::pair().unwrap();
        let pause = Pause {
            least: Duration::ZERO,
            quiet: Duration::from_secs(60),
            most: Duration::from_millis(300),
        };
        let work = spawn(move || pause.wait(&mut requests));
        while !work.is_finished() {
            // This fails once the other end is gone.
            let _ = sender.write(&[0]);
            sleep(Duration::from_millis(10));
        }
        assert!(work.join().unwrap().is_ok());
    }

    #[test]
    fn messages_say_what_is_lost() {
        assert_eq!(
            Step::CLEANING_UP.warning(),
            "still cleaning up. Pressing Ctrl-C again quits at once"
        );
        assert_eq!(
            Step::storing(None, &[]).warning(),
            "still making sure that your folders contain everything. Pressing Ctrl-C again quits at once, but then \
             what programs have written last may be missing in your folders"
        );
        let builds = Finish {
            title: "the results",
            loss: "they have to be built again",
            is_needed: "true",
            script: "",
        };
        let loss = |step: Step| step.loss.unwrap().into_owned();
        let kept = Some("the caches");
        assert_eq!(
            loss(Step::storing(kept, std::slice::from_ref(&builds))),
            "the caches of this session are lost, what programs have written last may be missing in your folders, and \
             they have to be built again"
        );
        assert_eq!(
            loss(Step::asking(kept, &[&builds])),
            "it is not remembered, they have to be built again, and the caches of this session are lost"
        );
        // The VM has said that there is nothing.
        assert_eq!(loss(Step::asking(None, &[])), "it is not remembered");
        assert_eq!(
            loss(Step::finishing(&builds, &[], kept)),
            "they have to be built again, and the caches of this session are lost"
        );
        assert_eq!(
            Step::saving("the caches").farewell(),
            "quitting while still saving the caches. Now those that are not saved yet stay as they were before this \
             session"
        );
    }
}

//! Sets the clock of the VM after the Mac has slept.
//!
//! The clock of the VM stands still while the Mac sleeps, and so does [`Instant`], but not the time of day. When these two
//! disagree, the Mac has slept, or somebody has changed its clock. In both cases, the VM needs the new time.

use std::{
    io::{BufRead, BufReader, Read, Write},
    os::unix::net::UnixStream,
    thread::sleep,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use anyhow::{Result, ensure};

/// Also how late the clock can be right after the Mac wakes up.
const INTERVAL: Duration = Duration::from_secs(1);
/// macOS corrects its clock in smaller steps than this.
const TOLERANCE: Duration = Duration::from_secs(1);
const TIMEOUT: Duration = Duration::from_secs(5);
/// Root in the VM may have ended the agent.
const ATTEMPTS: u32 = 30;
/// More than an answer needs
const LONGEST_ANSWER: u64 = 1 << 10;

/// Sets the clock whenever it is necessary. Never returns.
pub fn watch(set: &dyn Fn() -> Result<()>) {
    let start = Instant::now();
    let mut clock = Clock::new(now(), Duration::ZERO);
    loop {
        sleep(INTERVAL);
        if clock.is_wrong(now(), start.elapsed()) {
            clock.tried(set().is_ok());
        }
    }
}

/// What the VM believes.
struct Clock {
    /// The time of day at which [`Instant`] would be zero
    begin: Duration,
    found: Duration,
    attempts: u32,
}

impl Clock {
    fn new(now: Duration, elapsed: Duration) -> Self {
        let begin = now.saturating_sub(elapsed);
        Self {
            begin,
            found: begin,
            attempts: 0,
        }
    }

    fn is_wrong(&mut self, now: Duration, elapsed: Duration) -> bool {
        self.found = now.saturating_sub(elapsed);
        self.found.abs_diff(self.begin) > TOLERANCE
    }

    fn tried(&mut self, has_worked: bool) {
        self.attempts += 1;
        if has_worked || self.attempts >= ATTEMPTS {
            self.begin = self.found;
            self.attempts = 0;
        }
    }
}

fn now() -> Duration {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
}

/// Tells the guest agent the time.
pub fn set(mut agent: UnixStream) -> Result<()> {
    agent.set_read_timeout(Some(TIMEOUT))?;
    agent.set_write_timeout(Some(TIMEOUT))?;
    let time = now().as_nanos();
    let question =
        format!("{{\"execute\": \"guest-set-time\", \"arguments\": {{\"time\": {time}}}}}\n");
    agent.write_all(question.as_bytes())?;
    let mut answer = String::new();
    BufReader::new(agent.take(LONGEST_ANSWER)).read_line(&mut answer)?;
    ensure!(answer.contains("\"return\""), "the guest agent refuses it");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::thread::spawn;

    #[test]
    fn notices_that_the_mac_has_slept() {
        let seconds = Duration::from_secs;
        let mut clock = Clock::new(seconds(1000), seconds(0));
        assert!(!clock.is_wrong(seconds(1010), seconds(10)));
        assert!(!clock.is_wrong(Duration::from_millis(1_020_900), seconds(20)));
        assert!(clock.is_wrong(seconds(1100), seconds(30)));
        // The VM is not awake yet.
        clock.tried(false);
        assert!(clock.is_wrong(seconds(1101), seconds(31)));
        clock.tried(true);
        assert!(!clock.is_wrong(seconds(1102), seconds(32)));
        // Somebody has set the clock of the Mac back.
        assert!(clock.is_wrong(seconds(500), seconds(33)));
        for _ in 0..ATTEMPTS {
            clock.tried(false);
        }
        assert!(!clock.is_wrong(seconds(501), seconds(34)));
    }

    #[test]
    fn the_guest_agent_has_to_agree() {
        for (answer, is_ok) in [("{\"return\": {}}\n", true), ("{\"error\": {}}\n", false)] {
            let (own, mut agent) = UnixStream::pair().unwrap();
            let asked = spawn(move || {
                let mut question = String::new();
                BufReader::new(&agent).read_line(&mut question).unwrap();
                agent.write_all(answer.as_bytes()).unwrap();
                question
            });
            assert_eq!(set(own).is_ok(), is_ok);
            let question = asked.join().unwrap();
            assert!(question.contains("\"guest-set-time\""), "{question}");
        }
        let (own, agent) = UnixStream::pair().unwrap();
        drop(agent);
        assert!(set(own).is_err());
    }
}

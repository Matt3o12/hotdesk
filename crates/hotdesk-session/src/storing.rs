//! What happens once the program of a session has ended: the VM stores the folders, what it has to finish, and at last
//! the disks that later sessions get.

use std::{
    path::Path,
    time::{Duration, Instant},
};

use anyhow::{Error, Result, anyhow};
use hotdesk_notice::notice;
use hotdesk_rules::{Finish, Plan};
use hotdesk_ssh::Connection;

use crate::{
    Caches, Question,
    ending::{Step, list},
    summarize, title,
    vm::{CacheDisk, Vm},
};

/// How long the VM may take to store everything, from the moment when the program has ended. Usually this is a matter of
/// milliseconds, but the computer may be busy, and giving up loses data. The user can end the wait at any time.
const STORE_TIMEOUT: Duration = Duration::from_mins(10);

/// The user is told if it takes longer.
const NOTICEABLE: Duration = Duration::from_secs(1);

/// The time for storing everything. It starts when the program has ended.
pub struct Storing {
    deadline: Instant,
    noticeable: Instant,
    /// Until the user knows it
    message: Option<&'static str>,
}

impl Storing {
    pub fn new(message: &'static str) -> Self {
        Self::within(STORE_TIMEOUT, message)
    }

    pub fn within(limit: Duration, message: &'static str) -> Self {
        let start = Instant::now();
        Self {
            deadline: start + limit,
            noticeable: start + NOTICEABLE,
            message: Some(message),
        }
    }

    pub fn rest(&self) -> Duration {
        self.deadline.saturating_duration_since(Instant::now())
    }

    /// What every step gets that is not the last one. Each of them can hang, also because an agent wants that, and there
    /// is still time for the others then.
    pub fn half(&self) -> Duration {
        self.rest() / 2
    }

    /// Tells the user once if it takes longer than a moment. Returns when to call this again.
    pub fn check(&mut self) -> Instant {
        if self.message.is_some() && Instant::now() < self.noticeable {
            return self.noticeable;
        }
        if let Some(message) = self.message.take() {
            notice(message);
        }
        self.deadline
    }
}

/// What a session leaves
pub struct Left<'a> {
    pub plan: &'a Plan,
    pub question: Option<&'a Question<'a>>,
    pub caches: Option<&'a Caches<'a>>,
    /// One for each of [`Plan::kept`]
    pub disks: &'a [CacheDisk],
    /// The VM does not answer any more.
    pub is_lost: bool,
    /// Tells the user what is lost, as soon as that is certain. What follows can hang. The first text is for the log. It
    /// has no reason, because the VM can choose that.
    pub tell: &'a dyn Fn(&str, &str),
}

/// Lets the VM store everything, and stops it if there are disks to keep. No step depends on whether one before it has
/// succeeded. Returns what the VM says to the question.
pub fn store(
    left: &Left,
    vm: &mut Vm,
    root: &Connection,
    storing: &mut Storing,
) -> Option<Vec<u8>> {
    let signals = vm.signals;
    let kept = left.plan.kept();
    let title = left.caches.map(|_| title(&kept));
    let title = title.as_deref();

    let flushed = if left.is_lost {
        Err(anyhow!("the VM was lost"))
    } else {
        vm.flush(left.plan, root, storing)
    };
    let (parts, can_go_on) = match flushed {
        Ok(parts) => (parts, Ok(())),
        Err(error) => {
            let can_go_on = if left.is_lost {
                Err(error)
            } else {
                signals.check_over().and_then(|()| vm.check_running())
            };
            let all: Vec<_> = left.plan.finishes.iter().collect();
            // The rest will say itself what is missing.
            let message = unconfirmed(if can_go_on.is_ok() { &[] } else { &all });
            (left.tell)(&message, &message);
            // The VM may not have come as far as to say what it needs.
            (all, can_go_on)
        }
    };
    let mut answer = None;
    if can_go_on.is_ok()
        && let Some(question) = left.question
    {
        signals.begin_step(Step::asking(title, &parts));
        answer = vm.answer(question.script, root, storing);
    }
    if left.question.is_some() && answer.is_none() && signals.is_over() {
        let message =
            "what the next session should remember is lost, because you did not want to wait";
        (left.tell)(message, message);
    }
    if can_go_on.is_ok() {
        finish_parts(&parts, title, left, vm, root, storing);
    }

    // This stops everything in the VM, so it comes last.
    if let (Some(caches), Some(title)) = (left.caches, title) {
        let keep = |position: usize, disk: &Path| match kept.get(position) {
            Some(kept) => (caches.keep)(*kept, disk),
            None => Ok(()),
        };
        // Whoever has quit should read what was going on then.
        let can_save = can_go_on.and_then(|()| signals.check_over());
        let lost = can_save.and_then(|()| {
            signals.begin_step(Step::saving(title));
            vm.save_caches(left.plan, root, left.disks, storing, &keep)
        });
        for (what, reason) in summarize(&reasons(lost, kept.len()), &kept) {
            let message = format!("{what} are not saved");
            let rest = "The next one starts with those from before";
            (left.tell)(&message, &format!("{message}: {reason}. {rest}"));
        }
    }
    if !signals.is_over() {
        signals.begin_step(Step::CLEANING_UP);
    }
    answer
}

/// `others` is what the VM was not even asked to finish.
fn unconfirmed(others: &[&Finish]) -> String {
    let folders = "What programs have written last may be missing in your folders";
    let others = others.iter().map(|finish| finish.loss);
    let losses = list(std::iter::once(folders).chain(others));
    format!("the VM did not confirm that everything is stored. {losses}")
}

/// `title` stands for what the session saves after this, if anything.
fn finish_parts(
    parts: &[&Finish],
    title: Option<&str>,
    left: &Left,
    vm: &mut Vm,
    root: &Connection,
    storing: &mut Storing,
) {
    let signals = vm.signals;
    for (position, part) in parts.iter().enumerate() {
        let others = parts.get(position + 1..).unwrap_or_default();
        let result = signals.check_over().and_then(|()| {
            signals.begin_step(Step::finishing(part, others, title));
            vm.finish_part(part, root, storing)
        });
        if let Err(reason) = result {
            let what = format!("{} is not saved completely", part.title);
            (left.tell)(&what, &format!("{what}: {reason:#}. {}", part.loss));
        }
    }
}

/// Why each of these disks is lost, with its position. An error is about all of them.
fn reasons(lost: Result<Vec<(usize, Error)>>, count: usize) -> Vec<(usize, String)> {
    match lost {
        Ok(lost) => lost
            .into_iter()
            .map(|(position, reason)| (position, format!("{reason:#}")))
            .collect(),
        Err(reason) => (0..count)
            .map(|position| (position, format!("{reason:#}")))
            .collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hanging_steps_leave_time_for_the_last_one() {
        let limit = Duration::from_secs(600);
        let mut storing = Storing::within(limit, "");
        for _ in ["folders", "builds", "service"] {
            let half = storing.half();
            storing.deadline -= half;
        }
        assert!(storing.rest() > limit / 9, "{:?}", storing.rest());
        storing.deadline = Instant::now();
        assert_eq!(storing.half(), Duration::ZERO);
    }

    #[test]
    fn only_what_nobody_tries_is_lost_with_the_folders() {
        let builds = Finish {
            title: "the results",
            loss: "they have to be built again",
            is_needed: "true",
            script: "",
        };
        let folders = "the VM did not confirm that everything is stored. What programs have written last may be \
                       missing in your folders";
        assert_eq!(unconfirmed(&[]), folders);
        assert_eq!(
            unconfirmed(&[&builds]),
            format!("{folders}, and they have to be built again")
        );
    }
}

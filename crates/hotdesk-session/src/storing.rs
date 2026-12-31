//! What happens once the program of a session has ended: the VM stores the folders, what it has to finish, and at last
//! the disks that later sessions get.

use std::{
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use anyhow::{Error, Result, anyhow};
use hotdesk_notice::notice;
use hotdesk_rules::{Finish, Kept, Plan, key_title};

use crate::{
    ending::{Step, list},
    session::{Caches, Question},
    vm::Vm,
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
    pub caches: &'a Caches<'a>,
    /// One for each of [`Plan::kept`]
    pub disks: &'a [PathBuf],
    /// The VM does not answer any more.
    pub is_lost: bool,
    /// Tells the user what is lost, as soon as that is certain. What follows can hang. The first text is for the log. It
    /// has no reason, because the VM can choose that.
    pub tell: &'a dyn Fn(&str, &str),
}

/// Lets the VM store everything, and stops it if there are disks to keep. No step depends on whether one before it has
/// succeeded. Returns what the VM says to the question.
pub fn store(left: &Left, vm: &mut Vm, storing: &mut Storing) -> Option<Vec<u8>> {
    let signals = vm.signals;
    let kept = left.plan.kept();
    let title = (!kept.is_empty()).then(|| title(&kept));
    let title = title.as_deref();

    let flushed = if left.is_lost {
        Err(anyhow!("the VM was lost"))
    } else {
        vm.flush(left.plan, storing)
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
        answer = vm.answer(question.script, storing);
    }
    if left.question.is_some() && answer.is_none() && signals.is_over() {
        let message =
            "what the next session should remember is lost, because you did not want to wait";
        (left.tell)(message, message);
    }
    if can_go_on.is_ok() {
        finish_parts(&parts, title, left, vm, storing);
    }

    // This stops everything in the VM, so it comes last.
    if let Some(title) = title {
        let keep = |position: usize, disk: &Path| match kept.get(position) {
            Some(kept) => (left.caches.keep)(*kept, disk),
            None => Ok(()),
        };
        // Whoever has quit should read what was going on then.
        let can_save = can_go_on.and_then(|()| signals.check_over());
        let lost = can_save.and_then(|()| {
            signals.begin_step(Step::saving(title));
            vm.save_caches(left.plan, left.disks, storing, &keep)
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
    storing: &mut Storing,
) {
    let signals = vm.signals;
    for (position, part) in parts.iter().enumerate() {
        let others = parts.get(position + 1..).unwrap_or_default();
        let result = signals.check_over().and_then(|()| {
            signals.begin_step(Step::finishing(part, others, title));
            vm.finish_part(part, storing)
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

/// What the user calls the content of these disks.
pub fn title(kept: &[Kept]) -> String {
    let mut titles: Vec<_> = kept
        .iter()
        .map(|kept| match kept {
            Kept::Caches(_) => "the caches",
            Kept::ServiceData(data) => data.title,
        })
        .collect();
    titles.dedup();
    titles.join(" and ")
}

/// What is lost, and why. Says it only once if that is the same for all disks of the session.
fn summarize<'a>(lost: &'a [(usize, String)], kept: &[Kept]) -> Vec<(String, &'a str)> {
    if let [(_, reason), others @ ..] = lost
        && lost.len() == kept.len()
        && others.iter().all(|(_, other)| other == reason)
    {
        return vec![(format!("{} of this session", title(kept)), reason)];
    }
    let keys = kept.iter().filter(|kept| matches!(kept, Kept::Caches(_)));
    let has_keys = keys.count() > 1;
    lost.iter()
        .filter_map(|(position, reason)| {
            let kept = *kept.get(*position)?;
            let what = title(&[kept]);
            let what = match kept {
                Kept::Caches(key) if has_keys => {
                    format!("{what} of this session {}", key_title(key))
                }
                _ => format!("{what} of this session"),
            };
            Some((what, reason.as_str()))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use hotdesk_rules::{COPIED, ServiceData};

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

    #[test]
    fn the_same_reason_is_only_given_once() {
        let data = ServiceData {
            name: "service",
            title: "the data",
            folder: "/data".into(),
            kept: &[],
            finish: "",
        };
        let all = [
            Kept::Caches(":repo"),
            Kept::Caches("a"),
            Kept::ServiceData(&data),
        ];
        let lost = |kept: &[Kept], list: &[(usize, &str)]| {
            let own = |(position, reason): &(usize, &str)| (*position, (*reason).to_owned());
            let lost: Vec<_> = list.iter().map(own).collect();
            let summary = summarize(&lost, kept).into_iter();
            summary
                .map(|(what, reason)| format!("{what}: {reason}"))
                .collect::<Vec<_>>()
        };
        assert_eq!(lost(&all[..1], &[]), [""; 0]);
        let caches = "the caches of this session: full";
        assert_eq!(lost(&all[..1], &[(0, "full")]), [caches]);
        assert_eq!(lost(&all[..2], &[(0, "full"), (1, "full")]), [caches]);
        let a = "the caches of this session with the key 'a': full";
        assert_eq!(lost(&all[..2], &[(1, "full")]), [a]);
        assert_eq!(
            lost(&all[..2], &[(1, "full"), (0, "gone")]),
            [a, "the caches of this session with the key ':repo': gone"]
        );
        let copied = [Kept::Caches(":repo"), Kept::Caches(COPIED)];
        assert_eq!(
            lost(&copied, &[(1, "full")]),
            ["the caches of this session that new worktrees get a copy of: full"]
        );
        assert_eq!(
            lost(&all, &[(0, "full"), (1, "full"), (2, "full")]),
            ["the caches and the data of this session: full"]
        );
        // With a single key, nobody has to know it.
        let two = [all[0], all[2]];
        assert_eq!(lost(&two, &[(0, "full")]), [caches]);
        assert_eq!(
            lost(&two, &[(1, "full")]),
            ["the data of this session: full"]
        );
    }
}

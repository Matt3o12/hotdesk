//! How much CPU and memory of the host the running VMs use.
//!
//! The system of the host knows this. Neither the VM nor the hotdesk that has started it is asked, so a VM cannot falsify
//! the numbers, and it does not matter which version of hotdesk has started it.

#[cfg(target_os = "linux")]
#[path = "linux.rs"]
mod system;
#[cfg(target_os = "macos")]
#[path = "macos.rs"]
mod system;

#[cfg(test)]
mod integration;

use std::{
    collections::HashMap,
    io,
    path::PathBuf,
    thread::sleep,
    time::{Duration, Instant},
};

/// The time between the two measurements that the use of the CPU needs. With less, the numbers would vary too much, because
/// Linux only counts the time of a running thread every few milliseconds.
const INTERVAL: Duration = Duration::from_millis(100);

/// How to find a running VM
#[derive(Debug)]
pub struct Vm {
    /// The process that hotdesk has started. On Linux, it is the VM.
    pub process: Option<u32>,
    /// A file that no other VM has open. On a Mac, a process of the system is the VM, and this is how to find it.
    pub disk: PathBuf,
}

/// Something is missing if it cannot be found out.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Usage {
    /// In percent of one core
    pub cpu: Option<f64>,
    /// In bytes
    pub memory: Option<u64>,
}

/// What the system says about a process
struct Sample {
    cpu: Times,
    memory: u64,
}

/// How long each thread was on a CPU since its start, by its ID. If the system adds them up itself, there is only one entry.
type Times = HashMap<u32, Duration>;

/// What each of these VMs uses now. This takes a moment, which does not get longer with more VMs.
pub fn measure(vms: &[Vm]) -> Vec<Usage> {
    if vms.is_empty() {
        return Vec::new();
    }
    let processes = system::find(vms);
    let sample = || -> Vec<_> {
        let samples = processes.iter().map(|process| {
            let sample = system::sample((*process)?).ok()?;
            Some((Instant::now(), sample))
        });
        samples.collect()
    };
    let before = sample();
    sleep(INTERVAL);
    let pairs = before.into_iter().zip(sample());
    pairs
        .map(|(before, after)| {
            let usage = before.zip(after).map(|((start, before), (end, after))| {
                let cpu = between(&before.cpu, &after.cpu);
                let share = cpu.as_secs_f64() / end.duration_since(start).as_secs_f64();
                Usage {
                    cpu: Some(share * 100.0),
                    memory: Some(after.memory),
                }
            });
            usage.unwrap_or_default()
        })
        .collect()
}

/// The time on a CPU between two samples. A new thread counts in full. What one that has ended did in the meantime is not
/// known, so it counts nothing.
fn between(before: &Times, after: &Times) -> Duration {
    let threads = after.iter().map(|(thread, after)| {
        let before = before.get(thread).copied().unwrap_or_default();
        after.saturating_sub(before)
    });
    threads.sum()
}

fn invalid() -> io::Error {
    io::Error::from(io::ErrorKind::InvalidData)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn threads_can_start_and_end_between_the_samples() {
        let times = |times: &[(u32, u64)]| -> Times {
            let times = times.iter();
            times
                .map(|(thread, time)| (*thread, Duration::from_millis(*time)))
                .collect()
        };
        let before = times(&[(1, 5000), (2, 70), (3, 9000)]);
        // The second one waits, the third one has ended, and the fourth one is new.
        let after = times(&[(1, 5060), (2, 70), (4, 30)]);
        assert_eq!(between(&before, &after), Duration::from_millis(90));
        assert_eq!(between(&before, &times(&[])), Duration::ZERO);
    }
}

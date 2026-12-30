//! Only uses files in `/proc` that every process can read. A program can lock up the others, which would hide the VM here.

use std::{fs, io, time::Duration};

use crate::{Sample, Times, Vm, invalid};

pub fn find(vms: &[Vm]) -> Vec<Option<u32>> {
    vms.iter().map(|vm| vm.process).collect()
}

pub fn sample(process: u32) -> io::Result<Sample> {
    // The times of the whole process are only exact to 10 ms, which would be 10 percent here.
    let threads = fs::read_dir(format!("/proc/{process}/task"))?;
    // One that has just ended has no file any more.
    let times = threads.filter_map(|thread| {
        let thread = thread.ok()?;
        let id = thread.file_name().to_str()?.parse().ok()?;
        let times = fs::read_to_string(thread.path().join("schedstat")).ok()?;
        Some((id, time(&times)?))
    });
    let cpu: Times = times.collect();
    if cpu.is_empty() {
        // This kernel does not count them.
        return Err(invalid());
    }
    let status = fs::read_to_string(format!("/proc/{process}/status"))?;
    Ok(Sample {
        cpu,
        memory: resident(&status).ok_or_else(invalid)?,
    })
}

/// The first number is the time on a CPU in nanoseconds, including that of the VM's programs.
fn time(schedstat: &str) -> Option<Duration> {
    let time = schedstat.split_whitespace().next()?;
    time.parse().ok().map(Duration::from_nanos)
}

/// The memory that the process has in use, with that of the VM. The processes that share folders use the same memory, but
/// nobody adds theirs, so nothing counts twice.
fn resident(status: &str) -> Option<u64> {
    let mut lines = status.lines();
    let line = lines.find_map(|line| line.strip_prefix("VmRSS:"))?;
    let kib: u64 = line.trim().strip_suffix(" kB")?.parse().ok()?;
    kib.checked_mul(1024)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_of_the_kernel_are_understood() {
        assert_eq!(time("1500000 20 3\n"), Some(Duration::from_micros(1500)));
        assert_eq!(time(""), None);
        let status = "Name:\tcloud-hyperviso\nVmHWM:\t   9 kB\nVmRSS:\t  2048 kB\nThreads:\t3\n";
        assert_eq!(resident(status), Some(2 << 20));
        // As for a process that has just ended
        assert_eq!(resident("Name:\tcloud-hyperviso\n"), None);
    }
}

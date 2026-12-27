//! Files that whoever started hotdesk has left open, such as a pipe or a lock of a script.

use std::{fs, os::fd::BorrowedFd};

use rustix::io::{FdFlags, fcntl_getfd, fcntl_setfd};

/// Keeps them to hotdesk itself. A program that goes on after hotdesk, such as an update, would otherwise hold them open,
/// and somebody may wait for the end of a pipe or for a lock.
pub fn keep_to_ourselves() {
    // It lists the files that this process has open, on macOS and Linux.
    let Ok(files) = fs::read_dir("/dev/fd") else {
        return;
    };
    let numbers = files.filter_map(|file| file.ok()?.file_name().to_str()?.parse().ok());
    // One of them belongs to the list itself, and is closed before the next step.
    let numbers: Vec<i32> = numbers.filter(|number| *number > 2).collect();
    for number in numbers {
        #[allow(unsafe_code, reason = "there is no safe way to use a number")]
        // SAFETY: This only changes a flag of an open file, and nothing happens if there is none with this number.
        let file = unsafe { BorrowedFd::borrow_raw(number) };
        if let Ok(flags) = fcntl_getfd(file) {
            let _ = fcntl_setfd(file, flags | FdFlags::CLOEXEC);
        }
    }
}

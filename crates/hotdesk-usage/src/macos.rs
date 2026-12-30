//! Apple's framework runs each VM in a process of the system. It neither says which one that is nor what it uses, but the
//! system tells every user about their own processes: which files they have open, their CPU time and their memory.
//!
//! The crate `libproc` offers the same, but only builds with Clang's library.
#![allow(
    unsafe_code,
    reason = "the only interface of the system for this is one for C"
)]

use std::{
    ffi::{OsStr, c_int, c_void},
    fs, io,
    mem::zeroed,
    os::unix::{ffi::OsStrExt, fs::MetadataExt},
    path::Path,
    ptr::null_mut,
    time::Duration,
};

use crate::{Sample, Times, Vm, invalid};

/// The program of these processes
const PROGRAM: &str = "com.apple.Virtualization.VirtualMachine";

// From <sys/proc_info.h>, what the crate `libc` does not have
const PROC_ALL_PIDS: u32 = 1;
const PROC_PIDFDVNODEINFO: c_int = 1;

/// Called `vnode_fdinfo` there
#[repr(C)]
struct OpenFile {
    _how: [u64; 3],
    file: libc::vnode_info,
}

/// Tells files apart, whatever their paths are.
type FileId = (u64, u64);

pub fn find(vms: &[Vm]) -> Vec<Option<u32>> {
    let processes = processes().into_iter().filter(|process| is_vm(*process));
    let open: Vec<_> = processes
        .map(|process| (process, open_files(process)))
        .collect();
    vms.iter()
        .map(|vm| {
            let disk = fs::metadata(&vm.disk).ok()?;
            let disk = (disk.dev(), disk.ino());
            let (process, _) = open.iter().find(|(_, files)| files.contains(&disk))?;
            u32::try_from(*process).ok()
        })
        .collect()
}

pub fn sample(id: u32) -> io::Result<Sample> {
    let process = c_int::try_from(id).map_err(io::Error::other)?;
    // SAFETY: All fields are numbers, so zeros are valid.
    let mut usage: libc::rusage_info_v4 = unsafe { zeroed() };
    // SAFETY: The system writes a value of exactly this type for this version. The declaration has one pointer too many,
    // as in Apple's header.
    let result =
        unsafe { libc::proc_pid_rusage(process, libc::RUSAGE_INFO_V4, (&raw mut usage).cast()) };
    if result != 0 {
        return Err(io::Error::last_os_error());
    }
    let ticks = usage.ri_user_time.saturating_add(usage.ri_system_time);
    Ok(Sample {
        cpu: Times::from([(id, duration(ticks)?)]),
        // What the Activity Monitor shows. Unlike the resident memory, it includes what macOS has compressed, which still
        // belongs to the VM, and leaves out what other processes share.
        memory: usage.ri_phys_footprint,
    })
}

#[allow(
    deprecated,
    reason = "another crate for a single function is not worth it"
)]
fn duration(ticks: u64) -> io::Result<Duration> {
    let mut unit = libc::mach_timebase_info { numer: 0, denom: 0 };
    // SAFETY: The system only writes this value.
    unsafe { libc::mach_timebase_info(&raw mut unit) };
    let nanoseconds = u128::from(ticks) * u128::from(unit.numer);
    let nanoseconds = nanoseconds.checked_div(unit.denom.into());
    let nanoseconds = nanoseconds.and_then(|time| u64::try_from(time).ok());
    nanoseconds.map(Duration::from_nanos).ok_or_else(invalid)
}

fn processes() -> Vec<c_int> {
    read_list(|buffer, size| {
        // SAFETY: The system writes at most as many bytes as the buffer has.
        unsafe { libc::proc_listpids(PROC_ALL_PIDS, 0, buffer, size) }
    })
}

fn is_vm(process: c_int) -> bool {
    let mut path = [0_u8; libc::PROC_PIDPATHINFO_MAXSIZE as usize];
    // SAFETY: The system writes at most as many bytes as the buffer has.
    let length = unsafe {
        libc::proc_pidpath(
            process,
            path.as_mut_ptr().cast(),
            libc::PROC_PIDPATHINFO_MAXSIZE as u32,
        )
    };
    let path = usize::try_from(length).ok().and_then(|end| path.get(..end));
    path.is_some_and(|path| {
        Path::new(OsStr::from_bytes(path)).file_name() == Some(PROGRAM.as_ref())
    })
}

/// Nothing for a process of another user
fn open_files(process: c_int) -> Vec<FileId> {
    let open: Vec<libc::proc_fdinfo> = read_list(|buffer, size| {
        // SAFETY: The system writes at most as many bytes as the buffer has.
        unsafe { libc::proc_pidinfo(process, libc::PROC_PIDLISTFDS, 0, buffer, size) }
    });
    let files = open
        .iter()
        .filter(|open| open.proc_fdtype == libc::PROX_FDTYPE_VNODE as u32);
    files
        .filter_map(|open| file(process, open.proc_fd))
        .collect()
}

fn file(process: c_int, number: c_int) -> Option<FileId> {
    let size = c_int::try_from(size_of::<OpenFile>()).ok()?;
    // SAFETY: All fields are numbers, so zeros are valid.
    let mut open: OpenFile = unsafe { zeroed() };
    // SAFETY: The system writes at most as many bytes as the value has.
    let written = unsafe {
        libc::proc_pidfdinfo(
            process,
            number,
            PROC_PIDFDVNODEINFO,
            (&raw mut open).cast(),
            size,
        )
    };
    let file = open.file.vi_stat;
    (written == size).then_some((file.vst_dev.into(), file.vst_ino))
}

/// `call` writes as much of a list as fits into the buffer with this size, and returns the number of bytes. Without a
/// buffer, it returns how many it needs, with some to spare.
///
/// Only for entries that consist of numbers.
fn read_list<T>(call: impl Fn(*mut c_void, c_int) -> c_int) -> Vec<T> {
    let entries = |bytes: c_int| usize::try_from(bytes).unwrap_or(0) / size_of::<T>();
    // Negative if it fails
    let size = call(null_mut(), 0).max(0);
    let mut list = Vec::<T>::with_capacity(entries(size));
    let written = call(list.as_mut_ptr().cast(), size);
    // SAFETY: There is space for so many entries, and the system has written them.
    unsafe { list.set_len(entries(written.min(size))) };
    list
}

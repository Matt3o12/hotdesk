//! Mounts a disk of the host in a VM, in the setup script. The VM recognises the disk by its serial number.

const MOUNT: &str = include_str!("mount-disk.sh");

/// For a disk that only has programs, wherever they come from
pub const READ_ONLY: &str = "ro,nosuid,nodev";

/// For a new disk that hotdesk stores after the VM has unmounted it. Clearing all of it would write much for nothing.
pub const NEW: &str = "noinit_itable";

/// A line for the setup script, together with the function in it. It fails if the VM cannot use the disk. None of the
/// values may contain special characters.
pub fn script(serial: &str, folder: &str, options: &str) -> String {
    format!("{MOUNT}mount_disk {serial} {folder} {options}\n")
}

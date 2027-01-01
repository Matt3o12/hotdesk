//! What runs the VMs on this platform.

use std::path::{Path, PathBuf};

#[cfg(target_os = "linux")]
pub use hotdesk_cloud_hypervisor::host_memory_mib;
#[cfg(target_os = "linux")]
pub type Platform = hotdesk_cloud_hypervisor::CloudHypervisor;
#[cfg(target_os = "linux")]
pub const NAME: &str = "Cloud Hypervisor";
#[cfg(target_os = "macos")]
pub use hotdesk_mac::host_memory_mib;
#[cfg(target_os = "macos")]
pub type Platform = hotdesk_mac::Mac;
#[cfg(target_os = "macos")]
pub const NAME: &str = "Apple's Virtualization framework";

/// A program that hotdesk runs on the host. Without the folder for them, it is found through `PATH`.
pub fn tool(folder: Option<&Path>, name: &str) -> PathBuf {
    folder.map_or_else(|| name.into(), |folder| folder.join(name))
}

/// Gets a function that finds a program by its name.
#[cfg(target_os = "linux")]
pub fn new(tool: impl Fn(&str) -> PathBuf) -> Platform {
    Platform {
        program: tool("cloud-hypervisor"),
        virtiofsd: tool("virtiofsd"),
        start: tool("hotdesk-start-vm"),
    }
}

#[cfg(target_os = "macos")]
pub fn new(tool: impl Fn(&str) -> PathBuf) -> Platform {
    Platform::new(tool("hotdesk-mac-vm"))
}

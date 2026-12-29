//! What runs the VMs on this platform.

use std::path::PathBuf;

#[cfg(target_os = "linux")]
pub type Platform = hotdesk_cloud_hypervisor::CloudHypervisor;
#[cfg(target_os = "linux")]
pub const NAME: &str = "Cloud Hypervisor";
#[cfg(target_os = "macos")]
pub type Platform = hotdesk_mac::Mac;
#[cfg(target_os = "macos")]
pub const NAME: &str = "Apple's Virtualization framework";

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

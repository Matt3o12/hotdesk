//! Runs a VM with Apple's Virtualization framework.
//!
//! This is the only crate that talks to the framework, and it needs unsafe code for nearly every call. Nothing of that is
//! visible outside: the interface is safe, whatever a caller does with it.
//!
//! What makes it sound, and what every `SAFETY` comment refers to:
//!
//! - **Queue:** the framework wants everything about a VM on one serial queue, and calls back there. [`queue`] keeps the
//!   objects of the VM, and only hands them out on that queue. All objects are also created there, so none of them is ever
//!   used by two threads.
//! - **Lifetime:** what belongs to a VM is never freed. It ends with the process, which has only this VM.
//! - **Exceptions:** the framework throws one if a value is invalid. Such values are refused before. If it still throws,
//!   the process ends with the reason, because nobody knows the state of the framework then.
//! - **Panics:** one on the queue, or in anything that the framework calls, ends the process before it gets into the
//!   framework's code.
//! - **Entitlement:** without `com.apple.security.virtualization`, the framework refuses every VM with an error.

#![cfg(target_os = "macos")]
#![allow(
    unsafe_code,
    reason = "the bindings declare every call of the framework as unsafe"
)]

mod configuration;
#[cfg(test)]
mod integration;
mod queue;
mod vm;

use anyhow::{Result, anyhow, ensure};
use objc2::available;
use objc2_foundation::NSError;
use objc2_virtualization::{
    VZGenericPlatformConfiguration, VZLinuxRosettaAvailability, VZLinuxRosettaDirectoryShare,
};

pub use vm::{Handler, Vm};

/// Fails with the reason if this process cannot run VMs, for example because it has no entitlement. Starts none.
pub fn check() -> Result<()> {
    configuration::check()
}

/// Fails with the reason if VMs of this Mac cannot run VMs of their own.
pub fn check_nesting() -> Result<()> {
    let is_supported = available!(macos = 15.0) && {
        // SAFETY: It only returns a value, from any thread, and exists since macOS 15.
        unsafe { VZGenericPlatformConfiguration::isNestedVirtualizationSupported() }
    };
    ensure!(
        is_supported,
        "this Mac cannot run VMs inside of a VM. That needs an M3 chip or a newer one, and macOS 15 or newer"
    );
    Ok(())
}

/// Fails with the reason if this Mac has no Rosetta that works with the kernel of the VMs.
pub fn check_translator() -> Result<()> {
    // Older ones have a Rosetta that ends every program with "unhandled auxillary vector type 29" if the kernel is Linux
    // 6.13 or newer.
    ensure!(
        available!(macos = 26.0),
        "Rosetta only works in these VMs with macOS 26 or newer"
    );
    // SAFETY: It only returns a value, from any thread, and exists since macOS 13.
    let availability = unsafe { VZLinuxRosettaDirectoryShare::availability() };
    ensure!(
        availability != VZLinuxRosettaAvailability::NotInstalled,
        "Rosetta is not installed on this Mac. To install it, run 'softwareupdate --install-rosetta'"
    );
    ensure!(
        availability == VZLinuxRosettaAvailability::Installed,
        "this Mac has no Rosetta for Linux"
    );
    Ok(())
}

/// The framework often says the same twice. The domain and the number tell reasons apart that have the same text.
fn explain(error: &NSError) -> String {
    let mut text = error.localizedDescription().to_string();
    if let Some(reason) = error.localizedFailureReason().map(|text| text.to_string())
        && !text.contains(&reason)
    {
        text = format!("{text} {reason}");
    }
    format!("{text} ({} {})", error.domain(), error.code())
}

fn refused(error: &NSError) -> anyhow::Error {
    anyhow!("Apple's framework refuses this: {}", explain(error))
}

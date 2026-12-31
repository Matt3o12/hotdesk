//! The helper whose process is a VM on a Mac. hotdesk starts it.
//!
//!   hotdesk-mac-vm run ARGUMENT...
//!   hotdesk-mac-vm check | check-nesting | check-translator
//!
//! The VM ends with this process, however that ends, and that is how hotdesk ends it. It is not a security boundary: it can
//! do everything that hotdesk can.

#[cfg(target_os = "macos")]
mod channels;
#[cfg(target_os = "macos")]
mod clock;
#[cfg(target_os = "macos")]
mod connection;
#[cfg(all(test, target_os = "macos"))]
mod integration;
#[cfg(target_os = "macos")]
mod owner;
#[cfg(target_os = "macos")]
mod run;

#[cfg(target_os = "macos")]
fn main() -> std::process::ExitCode {
    run::main()
}

#[cfg(not(target_os = "macos"))]
fn main() -> std::process::ExitCode {
    eprintln!("this only works on macOS");
    std::process::ExitCode::FAILURE
}

//! The extensions that turn settings into rules: `[docker]`, `[kvm]`, `[nix]` and `[rosetta]`.
//!
//! Each module knows nothing of the others. Those for toolchains, such as `[cargo]`, only change the configuration, and are in
//! `hotdesk-toolchains`.

pub mod docker;
pub mod nix;
pub mod optional;

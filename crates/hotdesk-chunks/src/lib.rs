//! Passes on TCP connections between a VM and the host.
//!
//! Between them is a tunnel: vsock in the VM, and a Unix socket on the host. It cannot say how a
//! connection ends. If a VM finishes sending or closes a tunnel while its data is still on the way, macOS
//! forgets the end or drops the data. And neither side learns that a connection was reset. So both sides
//! send everything in [chunks](Writer), which also say how it ends, and nobody closes a tunnel before
//! everything has arrived.

mod breaker;
mod chunks;
mod connection;
mod places;

pub use crate::{
    breaker::Breaker,
    chunks::{Reader, Writer},
    connection::{STACK, pass_on, pass_on_until, refuse},
    places::{Place, Places},
};

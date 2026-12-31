//! The extension `[docker]`: Docker works in the VM.
//!
//! The image contains everything, see `nix/vm-image`, but nothing of it runs. Images and the build cache are kept
//! between sessions, on a disk of their own.

use hotdesk_rules::{Rule, ServiceData};

/// Stands for what Docker has stored, on the host.
pub const NAME: &str = "docker";

/// Where programs in the VM reach Docker
pub const SOCKET: &str = "/run/docker.sock";

/// All that comes back in later sessions. Nothing of containers, volumes, networks, plugins and what Docker remembers
/// about itself is in there.
const KEPT: &[&str] = &[
    // Which images there are, and what they are called
    "image", // The files of all layers
    "overlay2", "buildkit",
];

/// Only opens the socket, which takes a moment. The first program that connects to it starts Docker.
const ENABLE: &str = "systemctl start docker.socket\n";

/// What a session needs for it. Nothing if it is off.
pub fn rules(enable: bool) -> Vec<Rule> {
    if !enable {
        return Vec::new();
    }
    let data = ServiceData {
        name: NAME,
        title: "the Docker images",
        folder: "/var/lib/docker".into(),
        kept: KEPT,
        finish: include_str!("finish-docker.sh"),
    };
    vec![Rule::ServiceData(data), Rule::Script(ENABLE.to_owned())]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nothing_happens_if_it_is_off() {
        assert_eq!(rules(false), []);
        assert_eq!(rules(true).len(), 2);
    }
}

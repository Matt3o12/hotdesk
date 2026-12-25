//! The extension `[docker]`: Docker works in the VM.
//!
//! The image contains everything, see `nix/vm-image`, but nothing of it runs.

use hotdesk_rules::Rule;

/// Only opens the socket, which takes a moment. The first program that connects to it starts Docker.
const ENABLE: &str = "systemctl start docker.socket\n";

/// What a session needs for it. Nothing if it is off.
pub fn rules(enable: bool) -> Vec<Rule> {
    enable
        .then(|| Rule::Script(ENABLE.to_owned()))
        .into_iter()
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nothing_happens_if_it_is_off() {
        assert_eq!(rules(false), []);
        assert_eq!(rules(true).len(), 1);
    }
}

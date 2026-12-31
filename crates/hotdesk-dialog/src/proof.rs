//! Questions to the terminal whose answers the VM cannot send in advance.

use std::{collections::hash_map::RandomState, hash::BuildHasher};

const COUNT: usize = 3;

/// The numbers of random modes that do not exist. Terminals only say that they do not know them. A program in the VM can
/// have asked about all numbers before, but not about all of them in every order.
///
/// This is also what has come last, see [`Proof::push`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Proof([u16; COUNT]);

impl Proof {
    /// They are above the numbers of real modes, but some terminals have only 16 bits for them.
    pub fn new() -> Self {
        Self([(); COUNT].map(|()| 20_000 + u16::try_from(random() % 20_000).unwrap_or_default()))
    }

    /// `content` is before the last number. What the terminal says there, between the others and the last one, is about
    /// this content.
    pub fn question(self, content: &str) -> String {
        let [first, second, last] = self.0;
        format!("\x1b[?{first}$p\x1b[?{second}$p{content}\x1b[?{last}$p")
    }

    pub fn contains(self, mode: u16) -> bool {
        self.0.contains(&mode)
    }

    /// Adds what the terminal has said about a mode, and forgets the oldest one. The answer is there if this is the same
    /// as what was asked, so nothing else may be between.
    pub fn push(&mut self, mode: u16) {
        self.0.rotate_left(1);
        if let Some(last) = self.0.last_mut() {
            *last = mode;
        }
    }

    #[cfg(test)]
    pub fn answer(self, content: &str) -> String {
        self.question(content).replace("$p", ";0$y")
    }
}

pub fn random() -> u64 {
    RandomState::new().hash_one(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_exact_order_counts() {
        let asked = Proof([20_001, 20_001, 20_002]);
        let seen = |modes: &[u16]| {
            let mut last = Proof::default();
            modes.iter().any(|&mode| {
                last.push(mode);
                last == asked
            })
        };
        assert!(seen(&[20_001, 20_001, 20_002]));
        assert!(seen(&[20_001, 20_001, 20_001, 20_002]));
        assert!(!seen(&[20_001, 20_001, 7, 20_002]));
        let all: Vec<u16> = (20_000..40_000).collect();
        assert!(!seen(&all.repeat(3)));
    }
}

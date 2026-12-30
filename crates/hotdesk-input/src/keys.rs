//! Finds keys with Ctrl, such as Ctrl+V, in what a terminal sends.
//!
//! Programs in the VM can ask the terminal something, and the answer arrives like typed keys. An answer whose text the
//! VM may have chosen, such as the title of the window, is always enclosed, and nothing inside counts. Neither does
//! pasted text.

use std::time::Duration;

/// A terminal sends a sequence at once. After a longer pause, what looked like the start of an answer was a key, for
/// example Alt+].
const GAP: Duration = Duration::from_millis(100);

/// Longer than any sequence for a key
const MAX_SEQUENCE: usize = 64;

const PASTE_START: &[u8] = b"200";
const PASTE_END: &[u8] = b"\x1b[201~";

/// The letter of Ctrl+C
pub const CTRL_C: char = 'c';

#[derive(Debug, PartialEq, Eq)]
pub enum Part {
    /// To pass on unchanged
    Keys(Vec<u8>),
    Key {
        /// Its letter
        key: char,
        /// What the terminal has sent for it
        bytes: Vec<u8>,
        /// Otherwise, its beginning was already passed on.
        is_whole: bool,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum State {
    Ground,
    Escape,
    /// After `ESC [`
    Sequence(Vec<u8>),
    /// An answer of the terminal: OSC, DCS, APC, PM or SOS. The flag says that the last byte was ESC.
    Answer(bool),
    /// Pasted text, with the number of bytes of [`PASTE_END`] that have arrived
    Paste(usize),
    /// The number of bytes that belong to an event of the mouse in its oldest form, which can have any value.
    Mouse(u8),
}

#[derive(Debug)]
pub struct Keys {
    /// The letters of the keys to look for, together with Ctrl
    wanted: Vec<char>,
    state: State,
    /// The beginning of what may become one of the keys
    held: Vec<u8>,
}

impl Keys {
    pub fn new(wanted: Vec<char>) -> Self {
        Self {
            wanted,
            state: State::Ground,
            held: Vec::new(),
        }
    }

    /// Whether something waits for the rest of a sequence. If nothing comes soon, it needs [`Keys::release`].
    pub fn is_waiting(&self) -> bool {
        !self.held.is_empty()
    }

    /// What was held back. It is none of the keys.
    pub fn release(&mut self) -> Vec<u8> {
        std::mem::take(&mut self.held)
    }

    /// Forgets what has begun. Whoever has got that gets the rest, too.
    pub fn restart(&mut self) {
        self.state = State::Ground;
        self.held.clear();
    }

    /// The parts together are exactly these bytes, after what was held back.
    ///
    /// `pause` is how long nothing came although somebody waited for it. Time in which nobody did must not count:
    /// otherwise, a program in the VM that does not read could split an answer, and the rest would look like keys.
    pub fn feed(&mut self, bytes: &[u8], pause: Duration) -> Vec<Part> {
        // Pasted text can have any pause, and always has an end.
        if pause > GAP && !matches!(self.state, State::Paste(_)) {
            self.state = State::Ground;
        }

        let mut parts = Vec::new();
        // Where the current sequence begins in `keys`, unless that was passed on
        let mut start = self.is_waiting().then_some(0);
        let mut keys = self.release();
        for &byte in bytes {
            if byte == 0x1b || self.state == State::Ground {
                start = Some(keys.len());
            }
            keys.push(byte);
            if let Some(key) = self.step(byte) {
                let bytes = keys.split_off(start.unwrap_or(0));
                if !keys.is_empty() {
                    parts.push(Part::Keys(std::mem::take(&mut keys)));
                }
                parts.push(Part::Key {
                    key,
                    bytes,
                    is_whole: start.is_some(),
                });
            }
        }
        // Not after ESC alone, because that is a key, and would be late.
        if let (State::Sequence(content), Some(start)) = (&self.state, start)
            && content.iter().all(|byte| b"0123456789:;".contains(byte))
        {
            self.held = keys.split_off(start);
        }
        if !keys.is_empty() {
            parts.push(Part::Keys(keys));
        }
        parts
    }

    /// The key that this byte completes
    fn step(&mut self, byte: u8) -> Option<char> {
        self.next(byte).filter(|key| self.wanted.contains(key))
    }

    /// The same for all keys with Ctrl
    fn next(&mut self, byte: u8) -> Option<char> {
        let state = std::mem::replace(&mut self.state, State::Ground);
        self.state = match (state, byte) {
            (State::Ground, 0x01..=0x1a) => return Some(char::from(byte | 0x60)),
            (State::Ground | State::Escape | State::Sequence(_), 0x1b) => State::Escape,
            (State::Escape, b'[') => State::Sequence(Vec::new()),
            (State::Escape, b']' | b'P' | b'_' | b'^' | b'X') => State::Answer(false),
            (State::Sequence(mut content), 0x20..=0x3f) if content.len() < MAX_SEQUENCE => {
                content.push(byte);
                State::Sequence(content)
            }
            (State::Sequence(content), b'~') if content == PASTE_START => State::Paste(0),
            (State::Sequence(content), b'M') if content.is_empty() => State::Mouse(3),
            (State::Sequence(content), 0x40..=0x7e) => return key(&content, byte),
            (State::Mouse(left), _) if left > 1 => State::Mouse(left - 1),
            (State::Answer(was_escape), _) if byte != 0x07 && !(was_escape && byte == b'\\') => {
                State::Answer(byte == 0x1b)
            }
            (State::Paste(seen), _) => {
                let seen = if PASTE_END.get(seen) == Some(&byte) {
                    seen + 1
                } else {
                    usize::from(byte == 0x1b)
                };
                if seen == PASTE_END.len() {
                    State::Ground
                } else {
                    State::Paste(seen)
                }
            }
            _ => State::Ground,
        };
        None
    }
}

/// Terminals send a sequence instead of 0x16 if a program asks for it. The protocol of kitty:
/// `ESC [ key:shifted:usual ; modifiers:event u`. The one of xterm: `ESC [ 27 ; modifiers ; key ~`.
fn key(content: &[u8], end: u8) -> Option<char> {
    const CTRL: u32 = 4;
    const CAPS_LOCK: u32 = 64;
    const NUM_LOCK: u32 = 128;
    const RELEASE: u32 = 3;

    let content = std::str::from_utf8(content).ok()?;
    let mut parts = content.split(';').map(|part| {
        let numbers = part.split(':').map(|number| number.parse().unwrap_or(0));
        numbers.collect::<Vec<u32>>()
    });
    let mut next = || parts.next().unwrap_or_default();
    let (first, second, third) = (next(), next(), next());
    let at = |numbers: &[u32], place: usize| numbers.get(place).copied().unwrap_or(0);
    let letter = match (end, at(&first, 0)) {
        // For another script, such as Cyrillic, the terminal also says which key it would usually be.
        (b'u', 128..) => at(&first, 2),
        (b'u', letter) => letter,
        (b'~', 27) => at(&third, 0),
        _ => return None,
    };
    let modifiers = at(&second, 0).saturating_sub(1) & !(CAPS_LOCK | NUM_LOCK);
    if modifiers != CTRL || at(&second, 1) == RELEASE {
        return None;
    }
    char::from_u32(letter).filter(char::is_ascii_lowercase)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn new_keys() -> Keys {
        Keys::new(vec![CTRL_C, 'v'])
    }

    fn all(parts: &[Part]) -> Vec<u8> {
        let bytes = parts.iter().flat_map(|part| match part {
            Part::Keys(bytes) | Part::Key { bytes, .. } => bytes.clone(),
        });
        bytes.collect()
    }

    fn count(parts: &[Part]) -> usize {
        let found = parts.iter();
        found
            .filter(|part| matches!(part, Part::Key { key: 'v', .. }))
            .count()
    }

    /// How often Ctrl+V is found. It must not matter how the bytes are split, and none may be lost.
    fn found(bytes: &[u8]) -> usize {
        let mut keys = new_keys();
        let mut whole = keys.feed(bytes, Duration::ZERO);
        whole.push(Part::Keys(keys.release()));
        assert_eq!(all(&whole), bytes);
        for place in 0..=bytes.len() {
            let (one, two) = bytes.split_at(place);
            let mut keys = new_keys();
            let mut parts = keys.feed(one, Duration::ZERO);
            parts.extend(keys.feed(two, Duration::ZERO));
            parts.push(Part::Keys(keys.release()));
            assert_eq!(all(&parts), bytes);
            assert_eq!(count(&parts), count(&whole), "{bytes:?} at {place}");
        }
        let mut keys = new_keys();
        let single: Vec<_> = bytes
            .iter()
            .flat_map(|b| keys.feed(&[*b], Duration::ZERO))
            .collect();
        assert_eq!(count(&single), count(&whole), "{bytes:?} one by one");
        count(&whole)
    }

    #[test]
    fn ctrl_v_in_every_encoding() {
        for bytes in [
            &b"\x16"[..],
            b"abc\x16def",
            b"\x1b[118;5u",
            b"\x1b[118;5:1u",
            b"\x1b[118;5:2u",
            b"\x1b[118;69u",
            b"\x1b[118;133u",
            b"\x1b[1084::118;5u",
            b"\x1b[27;5;118~",
            b"\x1b[200~text\x1b[201~\x16",
            b"\x1b[I\x16",
            b"\x1b[<0;10;10M\x16",
            b"\x1bP>|ghostty 1.2\x1b\\\x16",
            b"\x1b]11;rgb:0000/0000/0000\x07\x16",
        ] {
            assert_eq!(found(bytes), 1, "{bytes:?}");
        }
        assert_eq!(found(b"\x16\x16a\x1b[118;5u"), 3);
        assert_eq!(found(b"\x1b[M !!\x16"), 1);
    }

    #[test]
    fn nothing_else() {
        for bytes in [
            &b"v"[..],
            b"\x1b[118u",
            b"\x1b[118;5:3u",
            b"\x1b[118;6u",
            b"\x1b[118;9u",
            b"\x1b[99;5u",
            b"\x1b[27;5;99~",
            b"\x1b[118;5R",
            b"\x1b[?118;5u",
            b"\x1b[200~a\x16b\x1b[118;5u\x1b[201~",
            b"\x1b[200~\x1b[20\x16\x1b[201~",
            // Answers whose text a program in the VM may have chosen
            b"\x1b]l\x16\x1b\\",
            b"\x1b]52;c;\x16\x07",
            b"\x1bP1$r\x16\x1b\\",
            b"\x1b_Gi=1;\x16\x1b\\",
            b"\x1b]l\x1b[118;5u\x1b\\",
            // The mouse, far to the right
            b"\x1b[M \x16\x16",
            b"\x1b[M\x16\x1b\x16",
        ] {
            assert_eq!(found(bytes), 0, "{bytes:?}");
        }
    }

    #[test]
    fn ctrl_c() {
        for (bytes, expected) in [
            (&b"\x03"[..], true),
            (b"\x1b[99;5u", true),
            (b"\x1b[1089::99;5u", true),
            (b"\x1b[27;5;99~", true),
            (b"\x1b[99;5:3u", false),
            (b"\x1b[99;6u", false),
            (b"\x1b[M \x03\x03", false),
            (b"\x1b[200~\x03\x1b[201~", false),
        ] {
            let mut keys = new_keys();
            let parts = keys.feed(bytes, Duration::ZERO);
            let found = parts
                .iter()
                .any(|part| matches!(part, Part::Key { key: CTRL_C, .. }));
            assert_eq!(found, expected, "{bytes:?}");
        }
    }

    #[test]
    fn other_keys_do_not_wait() {
        let mut keys = new_keys();
        for bytes in [&b"a"[..], b"\x1b", b"\x1b[A", b"\x1b[?1u", b"\x1b[200~text"] {
            assert_eq!(
                keys.feed(bytes, Duration::ZERO),
                [Part::Keys(bytes.to_vec())]
            );
            assert!(!keys.is_waiting());
        }
    }

    #[test]
    fn ctrl_v_is_whole_unless_its_start_was_passed_on() {
        let ctrl_v = |bytes: &[u8], is_whole| {
            let bytes = bytes.to_vec();
            let key = 'v';
            Part::Key {
                key,
                bytes,
                is_whole,
            }
        };
        let mut keys = new_keys();
        assert_eq!(keys.feed(b"\x1b[11", Duration::ZERO), []);
        assert_eq!(
            keys.feed(b"8;5uab", Duration::ZERO),
            [ctrl_v(b"\x1b[118;5u", true), Part::Keys(b"ab".to_vec())]
        );
        assert_eq!(keys.feed(b"\x1b[11", Duration::ZERO), []);
        assert_eq!(keys.release(), b"\x1b[11");
        assert_eq!(keys.feed(b"8;5u", Duration::ZERO), [ctrl_v(b"8;5u", false)]);
    }

    #[test]
    fn pauses() {
        let mut keys = new_keys();
        // Alt+] looks like the start of an answer.
        assert_eq!(count(&keys.feed(b"\x1b]", Duration::ZERO)), 0);
        assert_eq!(count(&keys.feed(b"\x16", Duration::ZERO)), 0);
        assert_eq!(count(&keys.feed(b"\x16", 2 * GAP)), 1);
        assert_eq!(count(&keys.feed(b"\x1b[200~", Duration::ZERO)), 0);
        assert_eq!(count(&keys.feed(b"\x16", 1000 * GAP)), 0);
    }
}

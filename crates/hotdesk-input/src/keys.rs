//! Finds keys with Ctrl, such as Ctrl+V, in what a terminal sends.
//!
//! Programs in the VM can ask the terminal something, and the answer arrives like typed keys. An answer whose text the
//! VM may have chosen, such as the title of the window, is always enclosed, and nothing inside counts. Neither does
//! pasted text.

use std::time::Duration;

/// A terminal sends a sequence at once. After a longer pause, what looked like the start of an answer was a key, for
/// example Alt+].
const GAP: Duration = Duration::from_millis(100);

/// The same for the start of a key that this holds back. It is shorter, because the user notices it.
const HELD_GAP: Duration = Duration::from_millis(50);

/// Longer than any sequence for a key
const MAX_SEQUENCE: usize = 64;

/// After ESC: OSC, DCS, APC, PM and SOS
const STARTS_OF_ANSWERS: &[u8] = b"]P_^X";

const PASTE_START: &[u8] = b"200";
const PASTE_END: &[u8] = b"\x1b[201~";

/// The letter of Ctrl+C
pub const CTRL_C: char = 'c';

#[derive(Debug, PartialEq, Eq)]
pub enum Part {
    /// To pass on unchanged
    Other {
        bytes: Vec<u8>,
        /// Whether somebody has pressed a key or pasted something, and the terminal has not said it by itself. If that is
        /// not clear, this is true.
        is_typed: bool,
    },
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
    /// See [`Part::Other`].
    is_typed: bool,
    /// An answer has paused for so long that it did not look like one any more. The BEL at its end would be Ctrl+G.
    is_cut_off: bool,
    /// The same right after its ESC, which could also have been the key. The next byte tells.
    is_after_escape: bool,
}

impl Keys {
    pub fn new(wanted: Vec<char>) -> Self {
        Self {
            wanted,
            state: State::Ground,
            held: Vec::new(),
            is_typed: false,
            is_cut_off: false,
            is_after_escape: false,
        }
    }

    fn is_waiting(&self) -> bool {
        !self.held.is_empty()
    }

    /// Whether the terminal is in the middle of something
    pub fn is_inside(&self) -> bool {
        self.state != State::Ground
    }

    /// If nothing comes for this long, it needs [`Keys::give_up`].
    pub fn patience(&self) -> Option<Duration> {
        match self.state {
            _ if self.is_waiting() => Some(HELD_GAP),
            // Pasted text can have any pause, and always has an end.
            State::Ground | State::Paste(_) => None,
            _ => Some(GAP),
        }
    }

    /// Stops waiting. Returns what was held back, whose rest can still come. Otherwise, nothing has begun any more.
    pub fn give_up(&mut self) -> Option<Part> {
        if self.is_waiting() {
            return Some(self.release());
        }
        self.cut_off();
        None
    }

    fn cut_off(&mut self) {
        self.is_cut_off |= matches!(self.state, State::Answer(_) | State::Mouse(_));
        self.is_after_escape |= self.state == State::Escape;
        self.state = State::Ground;
    }

    /// What was held back. It is none of the keys.
    pub fn release(&mut self) -> Part {
        Part::Other {
            bytes: std::mem::take(&mut self.held),
            is_typed: true,
        }
    }

    fn other(&mut self, bytes: Vec<u8>) -> Part {
        let is_typed = std::mem::take(&mut self.is_typed);
        Part::Other { bytes, is_typed }
    }

    /// Forgets what has begun. Whoever has got that gets the rest, too. But the end of an answer that was cut off can still
    /// come.
    pub fn restart(&mut self) {
        self.state = State::Ground;
        self.held.clear();
        self.is_typed = false;
    }

    /// The parts together are exactly these bytes, after what was held back.
    ///
    /// `pause` is how long nothing came although somebody waited for it. Time in which nobody did must not count:
    /// otherwise, a program in the VM that does not read could split an answer, and the rest would look like keys.
    pub fn feed(&mut self, bytes: &[u8], pause: Duration) -> Vec<Part> {
        if pause > GAP && !matches!(self.state, State::Paste(_)) {
            self.cut_off();
        }

        let mut parts = Vec::new();
        // Where the current sequence begins in `keys`, unless that was passed on
        let mut start = self.is_waiting().then_some(0);
        let mut keys = std::mem::take(&mut self.held);
        for &byte in bytes {
            if byte == 0x1b || self.state == State::Ground {
                start = Some(keys.len());
            }
            keys.push(byte);
            let was_typed = self.is_typed;
            let key = self.step(byte);
            if let Some(key) = key {
                self.is_typed = was_typed;
                let bytes = keys.split_off(start.unwrap_or(0));
                if !keys.is_empty() {
                    let keys = std::mem::take(&mut keys);
                    parts.push(self.other(keys));
                }
                self.is_typed = false;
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
        // A key, or the start of something that the terminal has not sent at once
        self.is_typed |= self.state == State::Escape;
        if !keys.is_empty() {
            parts.push(self.other(keys));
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
        let was_after_escape = std::mem::replace(&mut self.is_after_escape, false);
        let was_cut_off = std::mem::replace(&mut self.is_cut_off, false)
            || was_after_escape && STARTS_OF_ANSWERS.contains(&byte);
        self.is_typed |= match &state {
            State::Ground => byte != 0x1b,
            State::Escape => !b"\x1b[".contains(&byte) && !STARTS_OF_ANSWERS.contains(&byte),
            State::Sequence(content) => is_typed(content, byte),
            State::Paste(_) => true,
            State::Mouse(_) | State::Answer(_) => false,
        };
        self.state = match (state, byte) {
            (State::Ground, 0x07) if was_cut_off => State::Ground,
            (State::Ground, 0x01..=0x1a) => return Some(char::from(byte | 0x60)),
            (State::Ground | State::Escape | State::Sequence(_), 0x1b) => State::Escape,
            (State::Escape, b'[') => State::Sequence(Vec::new()),
            (State::Escape, _) if STARTS_OF_ANSWERS.contains(&byte) => State::Answer(false),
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
            (State::Ground, _) => {
                self.is_cut_off = was_cut_off;
                State::Ground
            }
            _ => State::Ground,
        };
        None
    }
}

/// Whether this byte completes a sequence that stands for a key, and not for something that the terminal reports: that a
/// key is up again, the mouse, the focus, or an answer to a question of a program
fn is_typed(content: &[u8], end: u8) -> bool {
    let is_end = (0x40..=0x7e).contains(&end);
    let is_report = match end {
        b'I' | b'O' => content.is_empty(),
        b'M' | b'm' | b'R' | b'c' | b'n' | b't' | b'y' => true,
        _ => content.starts_with(b"?") || is_release(content),
    };
    is_end && !is_report
}

/// Only in the protocol of kitty
fn is_release(content: &[u8]) -> bool {
    let modifiers = content.split(|byte| *byte == b';').nth(1);
    modifiers.is_some_and(|modifiers| modifiers.ends_with(b":3"))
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

    fn other(bytes: &[u8], is_typed: bool) -> Part {
        let bytes = bytes.to_vec();
        Part::Other { bytes, is_typed }
    }

    fn all(parts: &[Part]) -> Vec<u8> {
        let bytes = parts.iter().flat_map(|part| match part {
            Part::Other { bytes, .. } | Part::Key { bytes, .. } => bytes.clone(),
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
        whole.push(keys.release());
        assert_eq!(all(&whole), bytes);
        for place in 0..=bytes.len() {
            let (one, two) = bytes.split_at(place);
            let mut keys = new_keys();
            let mut parts = keys.feed(one, Duration::ZERO);
            parts.extend(keys.feed(two, Duration::ZERO));
            parts.push(keys.release());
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
                [other(bytes, bytes != b"\x1b[?1u")]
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
            [ctrl_v(b"\x1b[118;5u", true), other(b"ab", true)]
        );
        assert_eq!(keys.feed(b"\x1b[11", Duration::ZERO), []);
        assert_eq!(keys.release(), other(b"\x1b[11", true));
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

    #[test]
    fn what_the_terminal_says_is_not_typed() {
        let is_typed = |bytes: &[u8]| {
            let parts = new_keys().feed(bytes, Duration::ZERO);
            parts
                .iter()
                .any(|part| matches!(part, Part::Other { is_typed: true, .. }))
        };
        for bytes in [
            &b"a"[..],
            b"\x07",
            b"\x1b",
            b"\x1bx",
            b"\x1b[A",
            b"\x1bOP",
            b"\x1b[3~",
            b"\x1b[97u",
            b"\x1b[97;5:1u",
            b"\x1b[Ia",
            b"\x1b]11;x\x07a",
            b"\x1b[200~text\x1b[201~",
        ] {
            assert!(is_typed(bytes), "{bytes:?}");
        }
        for bytes in [
            &b"\x1b[I"[..],
            b"\x1b[O",
            b"\x1b[<35;10;10M",
            b"\x1b[M !!",
            b"\x1b[?1u",
            b"\x1b[?62;4c",
            b"\x1b[?2026;2$y",
            b"\x1b[1;1R",
            b"\x1b[103;5:3u",
            b"\x1b[1;1:3A",
            b"\x1b]11;rgb:0000/0000/0000\x07",
            b"\x1bP>|ghostty 1.2\x1b\\",
            // Nothing else was typed, so another key can follow.
            b"\x16",
        ] {
            assert!(!is_typed(bytes), "{bytes:?}");
        }
    }

    #[test]
    fn the_end_of_an_answer_is_not_ctrl_g() {
        let is_found = |parts: &[Part]| {
            let mut parts = parts.iter();
            parts.any(|part| matches!(part, Part::Key { key: 'g', .. }))
        };
        for (start, rest) in [
            (&b"\x1b]11;rgb:00"[..], &b"00/0000/0000\x07"[..]),
            (b"\x1b]11;rgb", b"\x07"),
            (b"\x1b", b"]11;rgb:0000/0000/0000\x07"),
        ] {
            let mut keys = Keys::new(vec!['g']);
            assert!(!is_found(&keys.feed(start, Duration::ZERO)));
            assert!(!is_found(&keys.feed(rest, 2 * GAP)), "{rest:?}");
            assert!(is_found(&keys.feed(b"\x07", 2 * GAP)));

            // hotdesk gives up, and then uses the terminal for something else.
            let mut keys = Keys::new(vec!['g']);
            keys.feed(start, Duration::ZERO);
            assert_eq!((keys.is_inside(), keys.patience()), (true, Some(GAP)));
            assert_eq!(keys.give_up(), None);
            assert_eq!((keys.is_inside(), keys.patience()), (false, None));
            keys.restart();
            assert!(!is_found(&keys.feed(rest, Duration::ZERO)), "{rest:?}");
        }
        // The user has pressed Esc, and the shortcut later.
        let mut keys = Keys::new(vec!['g']);
        keys.feed(b"\x1b", Duration::ZERO);
        assert!(is_found(&keys.feed(b"\x07", 2 * GAP)));
        keys.feed(b"\x1b", Duration::ZERO);
        assert_eq!(keys.give_up(), None);
        assert!(is_found(&keys.feed(b"\x07", Duration::ZERO)));
    }

    #[test]
    fn pasted_text_is_never_given_up() {
        let mut keys = new_keys();
        for (bytes, is_inside) in [
            (&b"\x1b[200~text"[..], true),
            (b"more\x1b[201", true),
            (b"~", false),
        ] {
            keys.feed(bytes, 1000 * GAP);
            assert_eq!((keys.is_inside(), keys.patience()), (is_inside, None));
        }
    }

    #[test]
    fn the_start_of_a_key_is_given_up_in_two_steps() {
        let mut keys = new_keys();
        keys.feed(b"\x1b[11", Duration::ZERO);
        assert_eq!(keys.patience(), Some(HELD_GAP));
        assert_eq!(keys.give_up(), Some(other(b"\x1b[11", true)));
        assert_eq!((keys.is_inside(), keys.patience()), (true, Some(GAP)));
        assert_eq!(keys.give_up(), None);
        assert!(!keys.is_inside());
    }
}

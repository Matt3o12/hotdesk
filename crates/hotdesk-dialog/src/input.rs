//! Splits what a terminal sends into keys and everything else, so that nothing but a key can be an answer.

/// Longer than any answer that is needed here. What is longer is not held back.
const MAX: usize = 1 << 20;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Token {
    /// One character, or a control character such as Ctrl+C
    Key(Vec<u8>),
    /// The end of a CSI sequence, and what is between
    Csi { content: Vec<u8>, end: u8 },
    /// A part of pasted text, with the marks around it
    Paste(Vec<u8>),
    /// A mouse report, an answer of the terminal, a function key or a key with Alt
    Other(Vec<u8>),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Answer {
    /// A key that is a character, without Ctrl or the like
    Key(char),
    /// Another key
    Other,
    /// Ctrl+C or Escape. They cancel, also if they come together with something else.
    Leave,
    /// Not a key that somebody has pressed
    Nothing,
}

#[derive(Debug, Default)]
pub struct Input {
    buffer: Vec<u8>,
    /// Pasted text can have any pause, and always has an end.
    is_pasting: bool,
    /// Also finds answers inside of pasted text, see [`Input::for_answers`].
    ignores_pastes: bool,
}

const PASTE_START: &[u8] = b"\x1b[200~";
const PASTE_END: &[u8] = b"\x1b[201~";

impl Input {
    /// For the time in which the terminal is asked something, and nobody looks for keys. Some terminals send long text in
    /// parts, and answer between them.
    pub fn for_answers() -> Self {
        Self {
            ignores_pastes: true,
            ..Self::default()
        }
    }

    /// Goes on after this. What has begun there, such as pasted text, is not over. If it is not clear yet what it is, it
    /// is taken away from `before`.
    pub fn after(before: &mut Vec<u8>) -> Self {
        let mut input = Self::default();
        input.feed(before);
        while input.next(false).is_some() {}
        before.truncate(before.len() - input.buffer.len());
        input
    }

    pub fn feed(&mut self, bytes: &[u8]) {
        self.buffer.extend(bytes);
    }

    /// Whether something has begun whose rest should already be there
    pub fn is_waiting(&self) -> bool {
        !self.buffer.is_empty() && !self.is_pasting
    }

    pub fn is_pasting(&self) -> bool {
        self.is_pasting
    }

    /// What is not complete, for somebody else who gets the rest
    pub fn release(&mut self) -> Vec<u8> {
        self.is_pasting = false;
        std::mem::take(&mut self.buffer)
    }

    /// The next complete token. If nothing more has come for a while, `is_late` takes what there is.
    pub fn next(&mut self, is_late: bool) -> Option<(Token, Vec<u8>)> {
        if self.is_pasting {
            let bytes = self.pasted()?;
            return Some((Token::Paste(bytes.clone()), bytes));
        }
        let length = match length(&self.buffer) {
            Some(length) => length,
            None if self.buffer.is_empty() => return None,
            None if is_late || self.buffer.len() > MAX => self.buffer.len(),
            None => return None,
        };
        let bytes: Vec<u8> = self.buffer.drain(..length).collect();
        self.is_pasting = bytes == PASTE_START && !self.ignores_pastes;
        Some((token(&bytes), bytes))
    }

    /// Everything up to the end, or up to what may be its start
    fn pasted(&mut self) -> Option<Vec<u8>> {
        let end = self
            .buffer
            .windows(PASTE_END.len())
            .position(|part| part == PASTE_END);
        let length = if let Some(position) = end {
            self.is_pasting = false;
            position + PASTE_END.len()
        } else {
            let part = (1..PASTE_END.len()).rev().find(|&count| {
                PASTE_END
                    .get(..count)
                    .is_some_and(|start| self.buffer.ends_with(start))
            });
            self.buffer.len() - part.unwrap_or(0)
        };
        (length > 0).then(|| self.buffer.drain(..length).collect())
    }
}

/// How many bytes belong together, if all of them are there
fn length(bytes: &[u8]) -> Option<usize> {
    let (&first, rest) = bytes.split_first()?;
    if first != 0x1b {
        let length = match first {
            0xc0..=0xdf => 2,
            0xe0..=0xef => 3,
            0xf0..=0xf7 => 4,
            _ => 1,
        };
        return (bytes.len() >= length).then_some(length);
    }
    match rest.first()? {
        b'[' => {
            let end = rest
                .iter()
                .skip(1)
                .position(|byte| !(0x20..=0x3f).contains(byte))?;
            let length = end + 3;
            match bytes.get(..length)? {
                // The oldest mouse reports have three more characters, which can be letters.
                b"\x1b[M" => mouse(bytes.get(length..)?).map(|more| length + more),
                _ => Some(length),
            }
        }
        b']' | b'P' | b'_' | b'^' | b'X' => {
            let is_end = |part: &[u8]| part.first() == Some(&7) || part == b"\x1b\\";
            let start = 2;
            let position = bytes
                .get(start..)?
                .windows(2)
                .position(is_end)
                .map(|position| start + position);
            match position {
                Some(position) if bytes.get(position) == Some(&7) => Some(position + 1),
                Some(position) => Some(position + 2),
                None => (bytes.last() == Some(&7)).then_some(bytes.len()),
            }
        }
        b'O' => (bytes.len() >= 3).then_some(3),
        // Escape twice
        0x1b => Some(1),
        _ => Some(2),
    }
}

/// How long three characters are. The program decides whether large numbers are one byte or a character of two bytes. If
/// both are possible, this takes the longer one: a lost key is better than a letter that nobody has typed.
fn mouse(bytes: &[u8]) -> Option<usize> {
    let mut length = 0;
    for _ in 0..3 {
        length += match bytes.get(length)? {
            0xc2..=0xdf if (0x80..=0xbf).contains(bytes.get(length + 1)?) => 2,
            _ => 1,
        };
    }
    (bytes.len() >= length).then_some(length)
}

fn token(bytes: &[u8]) -> Token {
    match bytes {
        _ if bytes == PASTE_START => Token::Paste(bytes.into()),
        [0x1b, b'[', content @ .., end] if *end != b'M' || !content.is_empty() => {
            if content.iter().all(|byte| (0x20..=0x3f).contains(byte)) {
                Token::Csi {
                    content: content.into(),
                    end: *end,
                }
            } else {
                Token::Other(bytes.into())
            }
        }
        [0x1b, _, ..] => Token::Other(bytes.into()),
        _ => Token::Key(bytes.into()),
    }
}

impl Token {
    pub fn answer(&self) -> Answer {
        match self {
            Self::Key(key) => match key.as_slice() {
                [key @ b'!'..=b'~'] => Answer::Key(char::from(*key)),
                [0x03 | 0x1b] => Answer::Leave,
                _ => Answer::Other,
            },
            // kitty: ESC [ key:shifted:usual ; modifiers:event ; text u
            Self::Csi { content, end: b'u' } => kitty(content),
            // xterm: ESC [ 27 ; modifiers ; key ~
            Self::Csi { content, end: b'~' } => match numbers(content).as_slice() {
                [first, modifiers, key] if first.first() == Some(&27) => {
                    answer(at(key, 0), at(modifiers, 0))
                }
                [first, ..] if first.first() == Some(&201) => Answer::Nothing,
                parts => pressed(parts),
            },
            // Arrows and other keys without a character. The missing letter would also be an answer of the terminal.
            Self::Csi {
                content,
                end: b'A'..=b'F' | b'H' | b'P' | b'Q' | b'S',
            } if !content.starts_with(b"?") => pressed(&numbers(content)),
            Self::Csi { .. } | Self::Paste(_) => Answer::Nothing,
            Self::Other(bytes) => match bytes.as_slice() {
                [0x1b, b'O', _] => Answer::Other,
                // With Alt. A backslash can also be the end of an answer.
                [0x1b, key] if !b"\\[]P_^X".contains(key) => Answer::Other,
                _ => Answer::Nothing,
            },
        }
    }

    /// Whether this can be from the keyboard, or from the rest of something that has arrived in pieces.
    pub fn is_key(&self) -> bool {
        match self {
            Self::Csi { content, end: b'u' } => !content.starts_with(b"?"),
            Self::Key(_)
            | Self::Paste(_)
            | Self::Csi {
                end: b'~' | b'A'..=b'H' | b'P'..=b'S',
                ..
            } => true,
            Self::Csi { .. } => false,
            // Mouse reports
            Self::Other(bytes) if bytes.starts_with(b"\x1b[M") => false,
            Self::Other(bytes) => !matches!(bytes.get(1), Some(b']' | b'P' | b'_' | b'^' | b'X')),
        }
    }
}

fn kitty(content: &[u8]) -> Answer {
    let parts = numbers(content);
    let get = |part: usize, place| parts.get(part).map_or(0, |part| at(part, place));
    // An answer to a query starts with "?", which is no number.
    let key = get(0, 0);
    // Locks, media keys, and modifiers alone. The keypad is between them.
    let is_no_key = matches!(key, 57_358..=57_360 | 57_428..=57_454);
    // 1 is a press, 2 a repeated one, 3 a release.
    if key == 0 || get(1, 1) > 1 || is_no_key {
        return Answer::Nothing;
    }
    answer(key, get(1, 0))
}

/// For a key without a character: not if it is released
fn pressed(parts: &[Vec<u32>]) -> Answer {
    match parts.get(1).map_or(0, |modifiers| at(modifiers, 1)) {
        0 | 1 => Answer::Other,
        _ => Answer::Nothing,
    }
}

fn answer(key: u32, modifiers: u32) -> Answer {
    const LOCKS: u32 = 64 | 128;
    let modifiers = modifiers.saturating_sub(1) & !LOCKS;
    match (key, modifiers) {
        (27, _) | (99, 4) => Answer::Leave,
        (0x21..=0x7e, 0) => char::from_u32(key).map_or(Answer::Other, Answer::Key),
        _ => Answer::Other,
    }
}

fn numbers(content: &[u8]) -> Vec<Vec<u32>> {
    let content = String::from_utf8_lossy(content);
    let part = |part: &str| part.split(':').map(|n| n.parse().unwrap_or(0)).collect();
    content.split(';').map(part).collect()
}

fn at(numbers: &[u32], place: usize) -> u32 {
    numbers.get(place).copied().unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::{
        Answer::{Key, Leave, Nothing, Other},
        *,
    };

    fn answers(bytes: &[u8]) -> Vec<Answer> {
        let mut input = Input::default();
        input.feed(bytes);
        let mut answers = Vec::new();
        while let Some((token, _)) = input.next(true) {
            answers.push(token.answer());
        }
        answers
    }

    #[test]
    fn only_a_key_is_an_answer() {
        for (bytes, expected) in [
            (&b"y"[..], Key('y')),
            (b"\x1b[121u", Key('y')),
            (b"\x1b[121;1:1u", Key('y')),
            (b"\x1b[121;129;121u", Key('y')),
            (b"\x1b[27;1;121~", Key('y')),
            (b"n", Key('n')),
            (b"Y", Key('Y')),
            (b"\r", Other),
            ("ü".as_bytes(), Other),
            (b"\x1b[121;5u", Other),
            (b"\x1b", Leave),
            (b"\x03", Leave),
            (b"\x1b[27u", Leave),
            (b"\x1b[99;5u", Leave),
            // Released, repeated, and a modifier alone
            (b"\x1b[121;1:3u", Nothing),
            (b"\x1b[121;1:2u", Nothing),
            (b"\x1b[57441;2u", Nothing),
            (b"\x1b[57360u", Nothing),
            // The keypad
            (b"\x1b[57399u", Other),
            (b"\x1b[57414u", Other),
            (b"\x1b[57427;129u", Other),
            // Focus, mouse and answers of the terminal
            (b"\x1b[I", Nothing),
            (b"\x1b[<0;12;3M", Nothing),
            (b"\x1b[Myyy", Nothing),
            (b"\x1b[?121u", Nothing),
            (b"\x1b[?62;22c", Nothing),
            (b"\x1b]ly\x1b\\", Nothing),
            (b"\x1b]52;c;y\x07", Nothing),
            (b"\x1bP1$ry\x1b\\", Nothing),
            (b"\x1b_Gi=1;y\x1b\\", Nothing),
            (b"\x1b[3;7R", Nothing),
            (b"\x1b\\", Nothing),
            // An arrow, Delete, a function key, and Alt
            (b"\x1b[A", Other),
            (b"\x1b[1;1:3A", Nothing),
            (b"\x1b[3~", Other),
            (b"\x1bOP", Other),
            (b"\x1by", Other),
        ] {
            assert_eq!(answers(bytes), [expected], "{:?}", bytes.escape_ascii());
        }
    }

    #[test]
    fn what_is_split_waits_for_the_rest() {
        let bytes = b"\x1b[M\x20yy\x1b]l y\x1b\\\x1b[200~y\x1b[201~\xc3\xbcy";
        let mut input = Input::default();
        let mut seen = Vec::new();
        for byte in bytes {
            input.feed(&[*byte]);
            while let Some((token, _)) = input.next(false) {
                seen.push(token.answer());
            }
        }
        // Pasted text comes in parts.
        let (paste, others) = (seen.len() - 4, seen.len() - 2);
        assert!(paste > 0 && seen.iter().take(others).all(|answer| *answer == Nothing));
        assert_eq!(seen.split_off(others), [Other, Key('y')]);
    }

    #[test]
    fn what_has_begun_before_goes_on() {
        let bytes = b"a\x1b[200~y\x1b[201~n";
        for place in 0..=bytes.len() {
            let (before, after) = bytes.split_at(place);
            let mut all = before.to_vec();
            let mut input = Input::after(&mut all);
            input.feed(after);
            let mut keys = Vec::new();
            while let Some((token, bytes)) = input.next(false) {
                all.extend(bytes);
                if let Token::Key(key) = token {
                    keys.extend(key);
                }
            }
            assert_eq!(all, bytes);
            assert!(!keys.contains(&b'y'), "{place}");
        }
    }

    #[test]
    fn pasted_text_waits_for_its_end() {
        let bytes = b"\x1b[200~y\x1b[20y\x1b\x1b[201~n";
        for size in 1..bytes.len() {
            let mut input = Input::default();
            let mut all = Vec::new();
            let mut others = Vec::new();
            for part in bytes.chunks(size) {
                input.feed(part);
                // A long pause after each part, but not in its first bytes
                let is_late = input.is_pasting();
                while let Some((token, bytes)) = input.next(is_late) {
                    all.extend(bytes);
                    if !matches!(token, Token::Paste(_)) {
                        others.push(token.answer());
                    }
                }
            }
            assert_eq!(all, bytes);
            assert_eq!(others, [Key('n')], "{size}");
            assert!(!input.is_pasting() && !input.is_waiting());
        }
    }
}

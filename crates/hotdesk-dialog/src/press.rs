//! Keys in the two protocols that describe them with numbers. Terminals use these if a program asks for it.

/// A key that was pressed, held or released
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Press {
    /// Its character, or a number that stands for a key without one. Never 0.
    pub key: u32,
    /// For another script, such as Cyrillic: which key it would usually be. 0 if the terminal does not say it.
    usual: u32,
    /// Ctrl and the like, as bits. Those that stay on, such as Caps Lock, are left out.
    pub modifiers: u32,
    /// 0 or 1 if it was pressed, 2 if it is held, and 3 if it was released
    event: u32,
}

impl Press {
    /// From what is between `ESC [` and the last byte. The protocol of kitty is
    /// `ESC [ key:shifted:usual ; modifiers:event ; text u`, and the one of xterm `ESC [ 27 ; modifiers ; key ~`.
    pub fn read(content: &[u8], end: u8) -> Option<Self> {
        const LOCKS: u32 = 64 | 128;
        let parts = numbers(content);
        let at = |part: usize, place| parts.get(part).map_or(0, |part| at(part, place));
        let (key, usual) = match end {
            b'u' => (at(0, 0), at(0, 2)),
            b'~' if at(0, 0) == 27 => (at(2, 0), 0),
            _ => return None,
        };
        // An answer to a question starts with "?", which is no number.
        (key != 0).then(|| Self {
            key,
            usual,
            modifiers: at(1, 0).saturating_sub(1) & !LOCKS,
            event: at(1, 1),
        })
    }

    /// Whether it was pressed just now, and is not held or released
    pub fn is_new(&self) -> bool {
        self.event <= 1
    }

    /// The letter that was pressed or held together with Ctrl, and nothing else
    pub fn with_ctrl(&self) -> Option<char> {
        const CTRL: u32 = 4;
        const RELEASE: u32 = 3;
        let letter = if self.key < 128 { self.key } else { self.usual };
        let letter = char::from_u32(letter).filter(char::is_ascii_lowercase);
        letter.filter(|_| self.modifiers == CTRL && self.event != RELEASE)
    }
}

/// The parts between semicolons, and the numbers in each. What is no number is 0.
pub fn numbers(content: &[u8]) -> Vec<Vec<u32>> {
    let content = String::from_utf8_lossy(content);
    let part = |part: &str| part.split(':').map(|n| n.parse().unwrap_or(0)).collect();
    content.split(';').map(part).collect()
}

pub fn at(numbers: &[u32], place: usize) -> u32 {
    numbers.get(place).copied().unwrap_or(0)
}

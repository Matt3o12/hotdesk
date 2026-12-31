//! What has to be written to the terminal before, during and after the dialog.
//!
//! Nobody knows in which state the program has left the terminal, so the terminal is asked for what matters.

use std::{collections::HashMap, fmt::Write};

use hotdesk_terminal::{INPUT_MODES, SIZE_REPORTS};

use crate::text::{FRAME, Layout, Style};

/// The three modes for the alternate screen. Some terminals know only one of them, and some do not see that another one
/// has the same effect.
const ALTERNATE: [u16; 3] = [47, 1047, 1049];

struct Mode {
    number: u16,
    /// What the dialog needs
    wanted: bool,
    /// How it is afterwards if the terminal does not say how it was
    usual: bool,
}

const MODES: [Mode; 6] = [
    // Reverse video
    Mode::new(5, false, false),
    // The origin of positions
    Mode::new(6, false, false),
    // Wrapping
    Mode::new(7, false, true),
    // The cursor
    Mode::new(25, false, true),
    // Left and right margins
    Mode::new(69, false, false),
    // Marks around pasted text, which could be a key otherwise. Without them, programs could run it, so they stay.
    Mode::new(2004, true, true),
];

impl Mode {
    const fn new(number: u16, wanted: bool, usual: bool) -> Self {
        Self {
            number,
            wanted,
            usual,
        }
    }
}

/// With this mode, the wheel of the mouse sends arrow keys on the alternate screen. Terminals that do not know it may do
/// the same, but there is nothing to change.
const WHEEL: u16 = 1007;

/// Without a question mark
const INSERT: u16 = 4;

/// Ends whatever the program was in the middle of. CAN drops a sequence. Some terminals do not know it inside of a
/// string, such as a title, so this also ends one. If the program has told the terminal to wait before it draws
/// something, that ends too. The rest is about old modes in which the terminal would not understand the queries, or
/// answer in another form: VT52, 8-bit answers, and no UTF-8. At last, text goes to the screen again, and not to the
/// status line, where some terminals show nothing at all.
pub const GROUND: &str = "\x18\x1b\\\x1b<\x1b F\x1b%G\x1b[?2026l\x1b[0$}";

/// No other character set than the usual one, and text replaces what was there.
const PLAIN_TEXT: &str = "\x1b[4l\x0f\x1b(B";

pub fn queries() -> String {
    let mut text = String::new();
    for mode in ALTERNATE
        .into_iter()
        .chain(MODES.map(|mode| mode.number))
        .chain([WHEEL])
        .chain(INPUT_MODES)
    {
        let _ = write!(text, "\x1b[?{mode}$p");
    }
    let _ = write!(text, "\x1b[{INSERT}$p");
    text
}

/// The mode and its state, from `ESC [ ? mode ; state $ y`. The one without a question mark is `INSERT`.
pub fn report(content: &[u8], end: u8) -> Option<(u16, u8)> {
    let content = std::str::from_utf8(content).ok()?;
    let content = content.strip_suffix('$').filter(|_| end == b'y')?;
    let (mode, state) = content.trim_start_matches('?').split_once(';')?;
    Some((mode.parse().ok()?, state.parse().ok()?))
}

/// Finds out about the screen in a terminal that knows the queries, but not the one for this, which is `WezTerm`.
///
/// Each screen has a saved cursor of its own. This saves the cursor, goes to the alternate screen, and brings the
/// saved one back. If that is the same one, nothing has changed, so it already was the alternate screen. Afterwards,
/// the other way round. Then it is the main screen, with the colours as before.
///
/// If the other saved cursor is at the same place, nobody can tell, and it stays the main screen. So the place is a
/// random one, but not in the first column, where a cursor is that nobody has saved. Nothing if the window is too small
/// for two places.
pub fn probe(rows: u16, columns: u16, random: u64) -> Option<String> {
    let place = |first: u16, size: u16, random: u64| {
        let places = u64::from(size.checked_sub(first).filter(|count| *count > 0)?);
        Some(random % places + u64::from(first))
    };
    let row = place(1, rows, random >> 32)?;
    let column = place(2, columns, random & u64::from(u32::MAX))?;
    let (below, right) = (row + 1, column + 1);
    Some(format!(
        "\x1b[6n\x1b[{row};{column}H\x1b[6n\x1b7\x1b[?47h\x1b8\x1b[6n\x1b[{below};{right}H\x1b[6n\x1b7\x1b[?47l\x1b8\x1b[6n"
    ))
}

/// Takes the five positions that [`probe`] asks for. Returns whether it was the alternate screen, and how to get back.
pub fn probed(positions: &[String]) -> Option<(bool, String)> {
    let [start, first, there, second, back] = positions else {
        return None;
    };
    let is_alternate = match (there == first, back == first) {
        (true, false) if back != second => true,
        (false, true) => false,
        // There is only one saved cursor, or the terminal is tiny.
        _ => return None,
    };
    let screen = if is_alternate { "\x1b[?47h" } else { "" };
    Some((is_alternate, format!("{screen}\x1b[{start}H")))
}

/// What the terminal has said about itself
#[derive(Debug, Clone, Default)]
pub struct State {
    pub modes: HashMap<u16, u8>,
    pub is_alternate: bool,
}

impl State {
    pub fn reports_size(&self) -> bool {
        self.is_set(SIZE_REPORTS) == Some(true)
    }

    fn is_set(&self, mode: u16) -> Option<bool> {
        match self.modes.get(&mode) {
            Some(1 | 3) => Some(true),
            Some(2 | 4) => Some(false),
            _ => None,
        }
    }

    /// Nothing if the terminal does not know
    pub fn reported(&self) -> Option<bool> {
        let known: Vec<bool> = ALTERNATE
            .iter()
            .filter_map(|&mode| self.is_set(mode))
            .collect();
        (!known.is_empty()).then(|| known.contains(&true))
    }

    /// Goes to a screen that may be overwritten, and clears it. The cursor, its colours and its character set are saved.
    ///
    /// An image can be above the text, and hide what this is about. Terminals should delete images when the screen is
    /// cleared. With `has_images`, this also uses the sequence of kitty for that.
    pub fn enter(&self, has_images: bool) -> String {
        let mut text = if self.is_alternate {
            "\x1b7"
        } else {
            "\x1b[?1049h"
        }
        .to_owned();
        for mode in MODES {
            set(&mut text, mode.number, mode.wanted);
        }
        if self.is_set(WHEEL) == Some(true) {
            set(&mut text, WHEEL, false);
        }
        let _ = write!(text, "{PLAIN_TEXT}\x1b[0m\x1b[2J");
        if has_images {
            text.push_str("\x1b_Ga=d,q=2\x1b\\");
        }
        text
    }

    /// After [`State::enter`], makes the screen what a program expects when it starts.
    ///
    /// The protocols for keys have no mode. The one of kitty keeps the settings from before for later. The one of xterm does
    /// not, so the program in the VM has to turn it on again by itself.
    pub fn lend(&self) -> String {
        let mut text = String::new();
        for (mode, is_set) in [(7, true), (25, true), (2004, false)] {
            set(&mut text, mode, is_set);
        }
        // A program in the VM that starts an editor turns them off by itself, but another one can still use them.
        self.set_input_modes(&mut text, false);
        text.push_str("\x1b>\x1b[>0u\x1b[>4m\x1b[0m\x1b[2J\x1b[H");
        text
    }

    /// The state from before [`State::lend`]. `is_same` is whether the program has left the alternate screen on.
    pub fn take_back(&self, is_same: bool) -> String {
        let mut text = if is_same { "" } else { "\x1b[?1049h" }.to_owned();
        text.push_str("\x1b[<u");
        self.set_input_modes(&mut text, true);
        text
    }

    fn set_input_modes(&self, text: &mut String, is_set: bool) {
        for mode in INPUT_MODES {
            if self.is_set(mode) == Some(true) {
                set(text, mode, is_set);
            }
        }
    }

    /// After this, only a program on the alternate screen has to draw it again.
    pub fn leave(&self) -> String {
        // The end of what the terminal should draw at once may be missing, if it has not taken everything.
        let mut text = "\x1b[?2026l\x1b[0m\x1b[2J".to_owned();
        for mode in MODES {
            let is_set = self.is_set(mode.number).unwrap_or(mode.usual);
            set(&mut text, mode.number, is_set);
        }
        if self.is_set(WHEEL) == Some(true) {
            set(&mut text, WHEEL, true);
        }
        if self.is_set(INSERT) == Some(true) {
            let _ = write!(text, "\x1b[{INSERT}h");
        }
        text.push_str(if self.is_alternate {
            "\x1b8"
        } else {
            "\x1b[?1049l"
        });
        text
    }
}

fn set(text: &mut String, mode: u16, is_set: bool) {
    let _ = write!(text, "\x1b[?{mode}{}", if is_set { 'h' } else { 'l' });
}

/// The lines around a dialog
struct Frame {
    top: [char; 2],
    bottom: [char; 2],
    line: char,
    side: char,
}

const ASCII: Frame = Frame {
    top: ['+', '+'],
    bottom: ['+', '+'],
    line: '-',
    side: '|',
};

const UNICODE: Frame = Frame {
    top: ['╭', '╮'],
    bottom: ['╰', '╯'],
    line: '─',
    side: '│',
};

const NAME: &str = " hotdesk ";

/// The dialog with its keys, and how to find out whether the user sees it
pub struct View {
    pub text: String,
    /// Where the terminal has to say that the cursor is, in this order
    pub positions: Vec<Vec<u8>>,
}

/// Some terminals have modes in which text is printed, or belongs to a file, while they do everything else as usual. Nobody
/// knows all of them, so this looks at what text does: a space has to move the cursor. This is checked before the dialog and
/// after it, because such a mode can end by itself in between. The space is one that the dialog has anyway.
///
/// If the window is too small, there is nothing to agree to, and this checks nothing.
pub fn show(layout: &Layout, rows: usize, columns: usize, is_unicode: bool) -> View {
    // The terminal waits until it has everything, because the user already sees most of it.
    let dialog = format!(
        "\x1b[?2026h{}\x1b[?2026l",
        draw(layout, rows, columns, is_unicode, true)
    );
    if !layout.fits {
        return View {
            text: dialog,
            positions: Vec::new(),
        };
    }
    let (top, left) = corner(layout, rows, columns);
    // Next to the frame, in the first line of the dialog. The terminal counts from 1.
    let (row, column) = (top + 2, left + 2);
    let check = format!("\x1b[{row};{column}H\x1b[6n \x1b[6n");
    let place = |column: usize| format!("{row};{column}").into_bytes();
    let positions = [place(column), place(column + 1)];
    View {
        // The last output of the program could have come after the start of the dialog. Positions count from the corner of
        // the window.
        text: format!("{PLAIN_TEXT}\x1b[?6l{check}{dialog}{check}"),
        positions: [positions.clone(), positions].concat(),
    }
}

/// The first row and column of the dialog with its frame, from 0
fn corner(layout: &Layout, rows: usize, columns: usize) -> (usize, usize) {
    let edge = usize::from(layout.fits);
    let top = rows.saturating_sub(layout.lines.len() + 2 * edge) / 2;
    let left = columns.saturating_sub(layout.width + FRAME * edge) / 2;
    (top, left)
}

/// Covers the whole screen. Without `has_keys`, the place for what the keys do stays empty.
///
/// The colours are numbers, because a program can change what the usual ones and those with names look like, also to
/// the same colour for text and background.
pub fn draw(
    layout: &Layout,
    rows: usize,
    columns: usize,
    is_unicode: bool,
    has_keys: bool,
) -> String {
    const BACK: &str = "48;2;0;0;0";
    const FRONT: &str = "38;2;130;130;130";
    let frame = if is_unicode { &UNICODE } else { &ASCII };
    let edge = usize::from(layout.fits);
    let whole = layout.width + FRAME * edge;
    let (top, left) = corner(layout, rows, columns);
    let mut text = String::new();
    for row in 0..rows {
        // Nothing depends on what was there. ESC # 5 is a line of normal size.
        let _ = write!(text, "\x1b[{};1H\x1b#5\x1b[0;{FRONT};{BACK}m", row + 1);
        text.extend(std::iter::repeat_n(' ', columns));
        let mut at = |column: usize, what: &str| {
            let _ = write!(text, "\x1b[{};{}H{what}", row + 1, column + 1);
        };
        let Some(position) = row.checked_sub(top) else {
            continue;
        };
        let line = |count| frame.line.to_string().repeat(count);
        if layout.fits && position == 0 {
            let [start, end] = frame.top;
            let name = format!("\x1b[1;38;2;255;220;90m{NAME}\x1b[0;{FRONT};{BACK}m");
            let rest = line(whole.saturating_sub(NAME.len() + 3));
            at(left, &format!("{start}{}{name}{rest}{end}", frame.line));
            continue;
        }
        let Some(position) = position.checked_sub(edge) else {
            continue;
        };
        if layout.fits && position == layout.lines.len() {
            let [start, end] = frame.bottom;
            at(left, &format!("{start}{}{end}", line(whole - 2)));
        }
        let Some((style, content)) = layout.lines.get(position) else {
            continue;
        };
        if layout.fits {
            // Each at its place, because terminals do not agree on the width of some characters between them.
            at(left, &frame.side.to_string());
            at(left + whole - 1, &frame.side.to_string());
        }
        if *style == Style::Keys && !has_keys {
            continue;
        }
        let style = match style {
            Style::Title => "1;38;2;255;255;255",
            Style::Subject => "38;2;120;200;255",
            Style::Plain => "38;2;200;200;200",
            Style::Keys => "1;38;2;255;220;90",
        };
        at(
            left + FRAME / 2 * edge,
            &format!("\x1b[0;{style};{BACK}m{content}"),
        );
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Choice, Dialog, Subject};
    use std::time::Duration;

    #[test]
    fn the_keys_appear_later() {
        let dialog = Dialog {
            title: "Title".to_owned(),
            subjects: vec![Subject {
                name: "/ü".to_owned(),
                details: "size".to_owned(),
            }],
            text: "Text".to_owned(),
            choices: vec![Choice {
                key: 'y',
                meaning: "agree",
            }],
            otherwise: "cancel",
            delay: Duration::ZERO,
            limit: Duration::ZERO,
        };
        for is_unicode in [true, false] {
            let layout = Layout::new(&dialog, 24, 80, is_unicode);
            let before = draw(&layout, 24, 80, is_unicode, false);
            let view = show(&layout, 24, 80, is_unicode);
            assert!(!before.contains("agree") && !before.contains("cancel"));
            assert!(
                view.text
                    .contains("y  agree          any other key  cancel")
            );
            for text in [before, view.text] {
                assert!(text.contains("Title") && text.contains("Text"));
                assert_eq!(text.is_ascii(), !is_unicode);
            }
            assert_eq!(view.positions.len(), 4);
        }
    }

    /// A terminal has two saved cursors, or only one, which some use for both screens.
    #[test]
    fn the_saved_cursor_tells_the_screen() {
        let probe = |positions: [&str; 5]| probed(&positions.map(str::to_owned));
        let main = probe(["9;9", "3;7", "1;1", "2;8", "3;7"]);
        assert_eq!(main, Some((false, "\x1b[9;9H".to_owned())));
        let alternate = probe(["9;9", "3;7", "3;7", "2;8", "1;1"]);
        assert_eq!(alternate, Some((true, "\x1b[?47h\x1b[9;9H".to_owned())));
        assert_eq!(probe(["9;9", "3;7", "3;7", "2;8", "2;8"]), None);
        assert_eq!(probed(&["1;1".to_owned()]), None);
        // Both places are in the window.
        for random in [0, u64::MAX, 0x1234_5678_9abc_def0] {
            assert_eq!(super::probe(1, 80, random), None);
            assert_eq!(super::probe(24, 2, random), None);
            let probe = super::probe(2, 3, random).unwrap();
            assert!(probe.contains("\x1b[1;2H") && probe.contains("\x1b[2;3H"));
        }
    }

    #[test]
    fn a_program_of_the_host_gets_an_ordinary_screen() {
        let state = State {
            modes: [
                (9, 1),
                (1000, 1),
                (1001, 1),
                (1004, 2),
                (1006, 0),
                (2004, 1),
            ]
            .into(),
            is_alternate: false,
        };
        let (lent, back) = (state.lend(), state.take_back(true));
        for (text, letter) in [(&lent, 'l'), (&back, 'h')] {
            for mode in [9, 1000, 1001] {
                assert!(text.contains(&format!("\x1b[?{mode}{letter}")), "{text:?}");
            }
            // Those that were off or that the terminal does not know
            assert!(!text.contains("1004") && !text.contains("1006"));
        }
        assert!(lent.contains("\x1b[?2004l") && lent.contains("\x1b[?25h"));
        assert!(state.leave().contains("\x1b[?2004h"));
        // Otherwise, leaving it would clear the main screen.
        assert!(!back.contains("1049") && state.take_back(false).starts_with("\x1b[?1049h"));
    }

    #[test]
    fn everything_is_as_before() {
        let state = |modes: &[(u16, u8)], is_alternate| State {
            modes: modes.iter().copied().collect(),
            is_alternate,
        };
        let known = state(&[(2004, 2), (WHEEL, 1), (7, 2)], true);
        let enter = known.enter(true);
        for part in [
            "\x1b[?2004h",
            "\x1b[?1007l",
            "\x1b[2J",
            "\x1b_Ga=d,q=2\x1b\\",
        ] {
            assert!(enter.contains(part), "{part:?}");
        }
        assert!(!known.enter(false).contains("\x1b_"));
        for part in [
            "\x1b[?2026l",
            "\x1b[?2004l",
            "\x1b[?1007h",
            "\x1b[?7l",
            "\x1b[?25h",
        ] {
            assert!(known.leave().contains(part), "{part:?}");
        }
        assert!(state(&[(2004, 1)], false).leave().contains("\x1b[?2004h"));
        // If nobody knows, programs still get their marks, and the wheel is left alone.
        let unknown = state(&[(WHEEL, 0)], false);
        assert!(unknown.leave().contains("\x1b[?2004h"));
        assert!(!unknown.enter(false).contains("1007") && !unknown.leave().contains("1007"));
    }
}

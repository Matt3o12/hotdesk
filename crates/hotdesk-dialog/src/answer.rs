//! Decides which key is an answer.

use std::time::{Duration, Instant};

use crate::{
    Choice, END_LIMIT, Reply,
    input::{Answer, Input, Token},
    proof::Proof,
    screen::{View, report},
};

/// So long nothing may have been typed before a key counts. Somebody who types, and a key that is held down, look
/// different.
const QUIET: Duration = Duration::from_millis(200);

/// Nothing may be typed right after a choice. This is also how long the rest of a sequence may take. Pasted text and
/// everything that a terminal sends by itself look different.
const ALONE: Duration = Duration::from_millis(40);

/// How long the terminal may take for an answer. Then it is asked again, or at the end of the dialog, nobody waits any
/// more.
const PATIENCE: Duration = Duration::from_secs(1);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Phase {
    /// Nobody can see yet what the keys do.
    Silent,
    /// It was written at this time, but the terminal has not said yet that it is on the screen.
    Written(Instant),
    /// Keys count.
    Open,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    /// The user has to see now what the keys do, with the question of [`Judge::ask`].
    ShowKeys,
    /// The text has not appeared where it should. The window may have become smaller, or the terminal takes the text for
    /// something else.
    Misplaced,
    Reply(Reply),
}

pub struct Judge<'a> {
    choices: &'a [Choice],
    input: Input,
    phase: Phase,
    /// The questions to the terminal. The last one is for what is on the screen now.
    asked: Vec<Proof>,
    /// How many answers have not come so far
    owed: usize,
    /// What the terminal has said last
    seen: Proof,
    /// The positions of the cursor that it has reported since then
    positions: Vec<Vec<u8>>,
    /// Those that it has to report if the user can see the dialog
    expected: Vec<Vec<u8>>,
    /// Pasted text from before the dialog, whose start the program already has. So it also gets the rest.
    is_early_paste: bool,
    /// Not before this
    start: Instant,
    /// When something came that was typed, or that nobody understands
    typed: Instant,
    /// When the last bytes came
    last: Instant,
    /// A choice, if nothing follows
    chosen: Option<char>,
}

impl<'a> Judge<'a> {
    /// `input` can have the start of something from before the dialog.
    pub fn new(input: Input, delay: Duration, now: Instant) -> Self {
        Self {
            choices: &[],
            is_early_paste: input.is_pasting(),
            input,
            phase: Phase::Silent,
            asked: Vec::new(),
            owed: 0,
            seen: Proof::default(),
            positions: Vec::new(),
            expected: Vec::new(),
            start: now + delay,
            // The dialog may be the consequence of a key.
            typed: now,
            last: now,
            chosen: None,
        }
    }

    /// From the start, with these choices. What has begun to arrive still belongs together.
    pub fn restart(&mut self, choices: &'a [Choice], delay: Duration, now: Instant) {
        self.choices = choices;
        self.phase = Phase::Silent;
        self.asked.push(Proof::new());
        self.start = now + delay;
        self.typed = now;
        self.chosen = None;
    }

    /// What has to be written to show the dialog with its keys. The terminal answers in order, so keys that come before the
    /// answer are from somebody who could not see that yet. Writing alone does not say much: the terminal can be slow,
    /// or behind another connection.
    pub fn ask(&mut self, view: View, now: Instant) -> String {
        self.phase = Phase::Written(now);
        self.owed += 1;
        self.expected = view.positions;
        self.asked
            .last()
            .map_or_else(String::new, |proof| proof.question(&view.text))
    }

    /// When this needs [`Judge::feed`] although nothing has come
    pub fn deadline(&self) -> Option<Instant> {
        if self.input.is_pasting() {
            None
        } else if self.chosen.is_some() || self.input.is_waiting() {
            Some(self.last + ALONE)
        } else {
            match self.phase {
                Phase::Silent => Some(self.start.max(self.typed + QUIET)),
                // The answer can be damaged by something else that has come at the same time.
                Phase::Written(when) => Some(when + PATIENCE),
                Phase::Open => None,
            }
        }
    }

    /// Takes what the terminal has sent, or nothing if the deadline has passed. What the program should get goes to
    /// `rest`.
    pub fn feed(&mut self, bytes: Option<&[u8]>, now: Instant, rest: &mut Vec<u8>) -> Option<Step> {
        let is_late = bytes.is_none();
        if is_late
            && !self.input.is_waiting()
            && let Some(key) = self.chosen
        {
            return Some(Step::Reply(Reply::Chosen(key)));
        }
        if let Some(bytes) = bytes {
            self.input.feed(bytes);
            self.last = now;
        }
        let mut was_quiet = now >= self.typed + QUIET;
        let mut is_cancelled = false;
        let mut answers = Vec::new();
        while let Some((token, bytes)) = self.input.next(is_late) {
            if let Token::Csi { content, end: b'R' } = &token
                && self.owed > 0
            {
                self.positions.push(content.clone());
                continue;
            }
            if let Token::Csi { content, end } = &token
                && let Some((mode, _)) = report(content, *end)
            {
                let positions = std::mem::take(&mut self.positions);
                self.seen.push(mode);
                if self.asked.contains(&self.seen) {
                    self.owed = self.owed.saturating_sub(1);
                }
                if matches!(self.phase, Phase::Written(_)) && self.asked.last() == Some(&self.seen)
                {
                    if positions != self.expected {
                        return Some(Step::Misplaced);
                    }
                    self.phase = Phase::Open;
                    answers.clear();
                    was_quiet = now >= self.typed + QUIET;
                }
                if self.asked.iter().any(|proof| proof.contains(mode)) {
                    continue;
                }
            }
            let answer = token.answer();
            // This is safe as soon as the keys were written, also if the terminal never answers.
            is_cancelled |= answer == Answer::Leave && self.phase != Phase::Silent;
            let is_paste = matches!(token, Token::Paste(_));
            let is_for_program = if is_paste {
                self.is_early_paste
            } else {
                !token.is_key()
            };
            if is_for_program {
                rest.extend(bytes);
            } else {
                self.typed = now;
            }
            if is_paste {
                self.chosen = None;
                self.typed = now;
                self.is_early_paste &= self.input.is_pasting();
            }
            if is_late {
                self.typed = now;
            }
            // A key that is released changes nothing.
            if answer != Answer::Nothing || is_late {
                answers.push(answer);
            }
        }
        if is_cancelled {
            return Some(Step::Reply(Reply::Declined));
        }
        if self.phase != Phase::Open {
            let is_due = self.deadline().is_some_and(|deadline| now >= deadline);
            return (is_late && is_due).then_some(Step::ShowKeys);
        }
        if answers.is_empty() {
            return None;
        }
        // Something has followed, so that was no choice.
        let is_alone = self.chosen.take().is_none() && was_quiet;
        match answers.as_slice() {
            [Answer::Key(key)] if self.choices.iter().any(|choice| choice.key == *key) => {
                self.chosen = is_alone.then_some(*key);
                None
            }
            [Answer::Key(_) | Answer::Other] if is_alone => Some(Step::Reply(Reply::Declined)),
            _ => None,
        }
    }

    /// How long the end of the dialog has to wait for the rest of something that has begun to arrive. Otherwise, the
    /// program would get this rest, which could look like keys.
    pub fn unfinished(&self) -> Option<Duration> {
        if self.input.is_pasting() {
            // The program gets the rest of one from before the dialog.
            (!self.is_early_paste).then_some(END_LIMIT)
        } else if self.input.is_waiting() {
            Some(ALONE)
        } else {
            (self.owed > 0).then_some(PATIENCE)
        }
    }

    /// Like [`Judge::feed`], when the dialog already has an answer. No key reaches the program.
    pub fn finish(&mut self, bytes: Option<&[u8]>, now: Instant, rest: &mut Vec<u8>) {
        self.chosen = None;
        self.phase = Phase::Silent;
        self.feed(bytes, now, rest);
        if bytes.is_none() {
            self.input.release();
            self.owed = 0;
        }
    }

    /// The start of what the program gets the rest of
    pub fn release(&mut self) -> Vec<u8> {
        self.input.release()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CHOICES: [Choice; 1] = [Choice {
        key: 'y',
        meaning: "agree",
    }];
    const DELAY: u64 = 500;

    /// Asks, and returns what the terminal says.
    fn answer(judge: &mut Judge, now: Instant) -> String {
        answer_with(judge, now, "\x1b[2;3R\x1b[2;4R")
    }

    /// The same, but the terminal reports these positions.
    fn answer_with(judge: &mut Judge, now: Instant, positions: &str) -> String {
        let view = View {
            text: String::new(),
            positions: [&b"2;3"[..], b"2;4"].map(<[u8]>::to_vec).into(),
        };
        judge.ask(view, now);
        judge.asked.last().unwrap().answer(positions)
    }

    /// Sends these at these times, in milliseconds. Returns the answer with its time, when the keys appeared, and what is
    /// left for the program.
    fn judge(events: &[(u64, &str)]) -> (Option<(Reply, u64)>, u64, Vec<u8>) {
        judge_from(Input::default(), events)
    }

    fn judge_from(input: Input, events: &[(u64, &str)]) -> (Option<(Reply, u64)>, u64, Vec<u8>) {
        let start = Instant::now();
        let at = |time| start + Duration::from_millis(time);
        let mut judge = Judge::new(input, Duration::from_millis(DELAY), start);
        judge.restart(&CHOICES, Duration::from_millis(DELAY), start);
        let mut rest = Vec::new();
        let mut events = events.iter().peekable();
        let mut keys = 0;
        for time in 0..5000 {
            let mut reply = None;
            if let Some((_, bytes)) = events.next_if(|(when, _)| *when == time) {
                reply = judge.feed(Some(bytes.as_bytes()), at(time), &mut rest);
            } else if judge
                .deadline()
                .is_some_and(|deadline| at(time) >= deadline)
            {
                reply = judge.feed(None, at(time), &mut rest);
            }
            match reply {
                Some(Step::Reply(reply)) => return (Some((reply, time)), keys, rest),
                Some(Step::ShowKeys) => {
                    keys = time;
                    let answer = answer(&mut judge, at(time));
                    assert_eq!(
                        judge.feed(Some(answer.as_bytes()), at(time), &mut rest),
                        None
                    );
                }
                Some(Step::Misplaced) => panic!("the positions are right"),
                None => {}
            }
        }
        (None, keys, rest)
    }

    fn reply(events: &[(u64, &str)]) -> Option<Reply> {
        judge(events).0.map(|(reply, _)| reply)
    }

    #[test]
    fn one_key_answers() {
        assert_eq!(judge(&[]), (None, 500, vec![]));
        let yes = Some((Reply::Chosen('y'), 541));
        assert_eq!(judge(&[(501, "y")]), (yes, 500, vec![]));
        for key in [
            "n",
            "Y",
            "\r",
            " ",
            "\x03",
            "\x1b",
            "\x1b[99;5u",
            "\x1b[13u",
            "ü",
            "\x1b[A",
            "\x1by",
        ] {
            assert_eq!(reply(&[(501, key)]), Some(Reply::Declined), "{key:?}");
        }
        // With the protocol of kitty, a key is also released.
        let pressed = (600, "\x1b[121;1:1u");
        let released = (620, "\x1b[121;1:3u");
        assert_eq!(reply(&[pressed, released]), Some(Reply::Chosen('y')));
    }

    #[test]
    fn keys_that_come_too_early_do_not_count() {
        for key in ["y", "\x03", "\r", "\x1b[121u"] {
            assert_eq!(judge(&[(499, key)]), (None, 699, vec![]), "{key:?}");
        }
        // The user still types, or the key is held.
        let typed: Vec<_> = (0..20).map(|n| (n * 90, "y")).collect();
        assert_eq!(judge(&typed), (None, 19 * 90 + 200, vec![]));
        let held: Vec<_> = (0..20).map(|n| (n * 90, "\x1b[121;1:2u")).collect();
        assert_eq!(judge(&held), (None, 19 * 90 + 200, vec![]));
    }

    #[test]
    fn only_keys_count() {
        for text in [
            "yes",
            "\x1b[200~y\x1b[201~",
            "\x1b]11;y\x1b\\",
            "\x1b]52;c;y\x07",
            "\x1bP1$ry\x1b\\",
            "\x1b[?62;22c",
            "\x1b[Myyy",
            "\x1b[M \u{99}y",
            "\x1b[M \u{99}\u{99}",
            "\x1b[<0;12;3M",
            "\x1b[I",
        ] {
            assert_eq!(reply(&[(100, text), (900, text)]), None, "{text:?}");
            // In pieces
            let pieces: Vec<_> = text.split_inclusive(|_| true).collect();
            let pieces: Vec<_> = (900..).step_by(10).zip(pieces).collect();
            assert_eq!(reply(&pieces), None, "{text:?}");
        }
        // So late that the start looks like something of its own
        assert_eq!(reply(&[(900, "\x1b]11;"), (1000, "y")]), None);
    }

    #[test]
    fn what_the_terminal_says_is_for_the_program() {
        let events = [(100, "a\x1b[I"), (900, "\x1b[O\x1b]11;y\x07"), (950, "y")];
        let (reply, keys, rest) = judge(&events);
        // Nobody has typed anything, so the key counts.
        assert_eq!(reply, Some((Reply::Chosen('y'), 990)));
        assert_eq!(keys, 500);
        assert_eq!(rest, b"\x1b[I\x1b[O\x1b]11;y\x07");
    }

    #[test]
    fn pasted_text_is_never_an_answer() {
        // It pauses for a long time, also before the keys count.
        for start in [100, 900] {
            let paste = [(start, "\x1b[200~abc"), (start + 700, "y")];
            assert_eq!(reply(&paste), None);
            let end = [(start + 1400, "\x1b[2"), (start + 1500, "01~")];
            assert_eq!(reply(&[paste, end].concat()), None);
            let key = [(start + 2000, "y")];
            let events = [&paste[..], &end, &key].concat();
            let (reply, _, rest) = judge(&events);
            assert_eq!(reply, Some((Reply::Chosen('y'), start + 2040)));
            assert_eq!(rest, b"");
        }
        // The keys only appear after its end.
        let early = [(100, "\x1b[200~abc"), (1000, "\x1b[201~")];
        assert_eq!(judge(&early).1, 1200);
        assert_eq!(reply(&[(900, "y"), (910, "\x1b[200~a\x1b[201~")]), None);
    }

    /// The program already has the start of it.
    #[test]
    fn the_program_gets_all_of_an_earlier_paste() {
        let mut input = Input::default();
        input.feed(b"\x1b[200~a");
        while input.next(false).is_some() {}
        let events = [
            (100, "y"),
            (600, "\x1b[201~"),
            (1200, "\x1b[200~y\x1b[201~"),
        ];
        let (reply, keys, rest) = judge_from(input, &events);
        assert_eq!((reply, keys), (None, 800));
        assert_eq!(rest, b"y\x1b[201~");
    }

    #[test]
    fn keys_count_when_the_terminal_shows_what_they_do() {
        let start = Instant::now();
        let at = |time| start + Duration::from_millis(time);
        let mut rest = Vec::new();
        let mut judge = Judge::new(Input::default(), Duration::ZERO, start);
        judge.restart(&CHOICES, Duration::ZERO, start);
        assert_eq!(judge.feed(None, at(200), &mut rest), Some(Step::ShowKeys));
        let shown = answer(&mut judge, at(200));
        // It is slow, and the user has pressed a key before.
        assert_eq!(judge.feed(Some(b"y"), at(1000), &mut rest), None);
        let bytes = format!("y{shown}");
        assert_eq!(
            judge.feed(Some(bytes.as_bytes()), at(3000), &mut rest),
            None
        );
        assert_eq!(judge.deadline(), None);
        assert_eq!(judge.feed(Some(b"y"), at(3300), &mut rest), None);
        let yes = Some(Step::Reply(Reply::Chosen('y')));
        assert_eq!(judge.feed(None, at(3340), &mut rest), yes);

        // After another size, the answer to the old question does not help, and nobody else gets it.
        judge.restart(&CHOICES, Duration::ZERO, at(4000));
        assert_eq!(judge.feed(None, at(4200), &mut rest), Some(Step::ShowKeys));
        let old = answer(&mut judge, at(4200));
        judge.restart(&CHOICES, Duration::ZERO, at(4300));
        assert_eq!(judge.feed(None, at(4500), &mut rest), Some(Step::ShowKeys));
        let new = answer(&mut judge, at(4500));
        assert_eq!(judge.feed(Some(old.as_bytes()), at(4600), &mut rest), None);
        assert_eq!(judge.feed(Some(b"y"), at(5000), &mut rest), None);
        assert_ne!(judge.phase, Phase::Open);
        assert_eq!(judge.unfinished(), Some(PATIENCE));
        let bytes = format!("y{new}\x1b[I");
        judge.finish(Some(bytes.as_bytes()), at(5100), &mut rest);
        assert_eq!(judge.unfinished(), None);
        assert_eq!(rest, b"\x1b[I");
    }

    /// A judge that has just asked, and the answer
    fn asked(start: Instant) -> (Judge<'static>, String) {
        let mut judge = Judge::new(
            Input::default(),
            Duration::ZERO,
            start.checked_sub(QUIET).unwrap(),
        );
        judge.restart(&CHOICES, Duration::ZERO, start.checked_sub(QUIET).unwrap());
        let step = judge.feed(None, start, &mut Vec::new());
        assert_eq!(step, Some(Step::ShowKeys));
        let answer = answer(&mut judge, start);
        (judge, answer)
    }

    /// It has asked about every mode before, and the terminal is behind.
    #[test]
    fn the_vm_cannot_know_the_answer() {
        let start = Instant::now();
        let (mut judge, shown) = asked(start);
        let mut rest = Vec::new();
        let all = (20_000..40_000).map(|mode| format!("\x1b[?{mode};0$y"));
        let all = all.collect::<String>().repeat(2);
        assert_eq!(judge.feed(Some(all.as_bytes()), start, &mut rest), None);
        assert_eq!(judge.feed(Some(b"y"), start + QUIET, &mut rest), None);
        assert_ne!(judge.phase, Phase::Open);
        assert_eq!(judge.owed, 1);
        judge.feed(Some(shown.as_bytes()), start + QUIET, &mut rest);
        assert_eq!(judge.phase, Phase::Open);
    }

    /// Text does not move the cursor, so nobody can see it.
    #[test]
    fn a_hidden_dialog_has_no_answer() {
        let start = Instant::now();
        let prepared = "\x1b[2;3R\x1b[2;4R";
        for positions in ["\x1b[2;3R\x1b[2;3R", "\x1b[2;3R", ""] {
            let (mut judge, _) = asked(start);
            let wrong = answer_with(&mut judge, start, positions);
            let mut rest = Vec::new();
            // The VM has asked for positions before, so that the right ones come first.
            let bytes = format!("y{prepared}{wrong}y");
            let step = judge.feed(Some(bytes.as_bytes()), start + QUIET, &mut rest);
            assert_eq!(step, Some(Step::Misplaced), "{positions:?}");

            // If only the window was smaller, everything begins again. The key from before still does not count.
            judge.restart(&CHOICES, Duration::ZERO, start + QUIET);
            assert_eq!(judge.feed(None, start + 2 * QUIET, &mut rest), None);
            let shown = start + 3 * QUIET;
            assert_eq!(judge.feed(None, shown, &mut rest), Some(Step::ShowKeys));
            let bytes = answer(&mut judge, shown);
            assert_eq!(judge.feed(Some(bytes.as_bytes()), shown, &mut rest), None);
            assert_eq!(judge.phase, Phase::Open);
            assert_eq!(judge.feed(Some(b"y"), shown + QUIET, &mut rest), None);
            let step = judge.feed(None, shown + QUIET + ALONE, &mut rest);
            assert_eq!(step, Some(Step::Reply(Reply::Chosen('y'))));
            assert_eq!(rest, b"");
        }
    }

    #[test]
    fn a_lost_answer_does_not_matter() {
        let start = Instant::now();
        let mut rest = Vec::new();
        for damaged in [true, false] {
            for key in ["\x03", "\x1b\x1b", "\x1b[99;5u"] {
                let (mut judge, shown) = asked(start);
                if damaged {
                    // Alt+] at the same time
                    let bytes = format!("\x1b]{shown}");
                    judge.feed(Some(bytes.as_bytes()), start, &mut rest);
                    assert_eq!(judge.feed(None, start + ALONE, &mut rest), None);
                }
                let step = judge.feed(Some(key.as_bytes()), start + QUIET, &mut rest);
                assert_eq!(step, Some(Step::Reply(Reply::Declined)), "{key:?}");
            }
        }
        let (mut judge, _) = asked(start);
        assert_eq!(judge.deadline(), Some(start + PATIENCE));
        let again = start + PATIENCE;
        assert_eq!(judge.feed(None, again, &mut rest), Some(Step::ShowKeys));
        let shown = answer(&mut judge, again);
        assert_eq!(judge.feed(Some(shown.as_bytes()), again, &mut rest), None);
        assert_eq!(judge.phase, Phase::Open);
    }

    #[test]
    fn nothing_is_cut_at_the_end() {
        let start = Instant::now();
        let mut judge = Judge::new(Input::default(), Duration::ZERO, start);
        let mut rest = Vec::new();
        // The rest of this could look like keys for the program.
        judge.feed(Some(b"\x1b[200~a"), start, &mut rest);
        assert_eq!(judge.unfinished(), Some(END_LIMIT));
        judge.finish(Some(b"b"), start, &mut rest);
        assert_eq!(judge.unfinished(), Some(END_LIMIT));
        judge.finish(Some(b"\x1b[201~\x1b]11;a"), start, &mut rest);
        assert_eq!(
            (judge.unfinished(), rest.as_slice()),
            (Some(ALONE), &b""[..])
        );
        judge.finish(Some(b"b\x07"), start, &mut rest);
        assert_eq!(
            (judge.unfinished(), rest.as_slice()),
            (None, &b"\x1b]11;ab\x07"[..])
        );
    }

    #[test]
    fn without_choices_nobody_can_agree() {
        let start = Instant::now();
        let mut judge = Judge::new(Input::default(), Duration::ZERO, start);
        judge.restart(&[], Duration::ZERO, start);
        let mut rest = Vec::new();
        let step = judge.feed(None, start + QUIET, &mut rest);
        assert_eq!(step, Some(Step::ShowKeys));
        let bytes = answer(&mut judge, start + QUIET);
        assert_eq!(
            judge.feed(Some(bytes.as_bytes()), start + QUIET, &mut rest),
            None
        );
        let step = judge.feed(Some(b"y"), start + QUIET, &mut rest);
        assert_eq!(step, Some(Step::Reply(Reply::Declined)));
    }
}

//! Decides whether a file is opened, and asks the user about that.

use std::{
    path::Path,
    sync::mpsc::Receiver,
    time::{Duration, Instant},
};

use hotdesk_dialog::{Choice, Dialog, Reply, Subject};
use hotdesk_editor_request::Answer;
use hotdesk_input::Screen;

use crate::{Shortcut, copy::Copy, editor::Ended, requests::Job};

/// How old the shortcut may be when a request is handled
const SHORTCUT_LIMIT: Duration = Duration::from_secs(3);

/// How long the user has for an answer
const ANSWER_LIMIT: Duration = Duration::from_secs(30);

/// No key counts before this if the shortcut has opened something unexpected.
const WARNING_DELAY: Duration = Duration::from_secs(5);

const OPEN: Choice = Choice {
    key: 'y',
    meaning: "open",
};
const DECLINE_ALL: Choice = Choice {
    key: 'd',
    meaning: "decline all",
};

pub struct Chooser {
    shortcut: Option<Shortcut>,
    delay: Duration,
    declines_all: bool,
}

/// What to do with a request
#[derive(Debug, PartialEq, Eq)]
enum Choose {
    /// The copy gets this name.
    Open(String),
    Ask(Box<Dialog>),
    Decline,
}

/// Runs the editor with this file, and in the other folder.
pub type Run<'a> = dyn FnMut(&Path, &Path) -> Ended + 'a;

impl Chooser {
    pub fn new(shortcut: Option<Shortcut>, delay: Duration) -> Self {
        Self {
            shortcut,
            delay,
            declines_all: false,
        }
    }

    /// Answers the next request. See [`hotdesk_input::Answer`] for the rest.
    pub fn react(
        &mut self,
        waiting: &Receiver<Job>,
        screen: &mut impl Screen,
        pressed: Option<Instant>,
        run: &mut Run,
    ) -> Reply {
        let Ok(job) = waiting.try_recv() else {
            return Reply::Declined;
        };
        let (name, dialog) = match self.choose(&job.path, pressed, job.arrived, Instant::now()) {
            Choose::Open(name) => (Some(name), None),
            Choose::Ask(dialog) => (None, Some(dialog)),
            Choose::Decline => {
                let _ = job.answer.send((Answer::Declined, None));
                return Reply::Declined;
            }
        };
        let mut result = None;
        let mut edit = || {
            let name = name.as_deref();
            result = Some(edit(&job, name, run));
        };
        let reply = screen.lend(dialog.as_deref(), OPEN.key, &mut edit);
        self.declines_all |= reply == Reply::Chosen(DECLINE_ALL.key);
        // The user has seen the editor, whatever has happened to the screen after that.
        let answer = result.unwrap_or_else(|| {
            let answer = match reply {
                Reply::Impossible => Answer::UseVi,
                Reply::Expired => Answer::Expired,
                Reply::Chosen(_) | Reply::Declined | Reply::Stopped => Answer::Declined,
            };
            (answer, None)
        });
        let _ = job.answer.send(answer);
        reply
    }

    /// The VM can delay both the request and that anybody looks at it, so only the time now says how old the key is.
    fn choose(
        &self,
        path: &Path,
        pressed: Option<Instant>,
        arrived: Instant,
        now: Instant,
    ) -> Choose {
        let is_fresh = pressed.is_some_and(|pressed| {
            arrived >= pressed && now.saturating_duration_since(pressed) <= SHORTCUT_LIMIT
        });
        let subjects = vec![Subject {
            name: path.to_string_lossy().into_owned(),
            details: String::new(),
        }];
        match self.shortcut.filter(|_| is_fresh) {
            Some(shortcut) if path.extension() == Some(shortcut.extension.as_ref()) => {
                Choose::Open(format!("{}.{}", shortcut.name, shortcut.extension))
            }
            Some(Shortcut { agent, key, .. }) => Choose::Ask(Box::new(Dialog {
                title: format!(
                    "{agent} unexpectedly opened a file after you pressed Ctrl+{}:",
                    key.to_ascii_uppercase()
                ),
                subjects,
                text: "Please make sure that you really want to open it on your computer. If you \
                       think this is a bug in hotdesk, please report it."
                    .to_owned(),
                choices: vec![OPEN],
                otherwise: "decline",
                delay: self.delay.max(WARNING_DELAY),
                limit: ANSWER_LIMIT,
            })),
            None if self.declines_all => Choose::Decline,
            None => Choose::Ask(Box::new(Dialog {
                title: "Open this file in your editor?".to_owned(),
                subjects,
                text: "A program in the VM wants you to edit it.".to_owned(),
                choices: vec![OPEN, DECLINE_ALL],
                otherwise: "decline",
                delay: self.delay,
                limit: ANSWER_LIMIT,
            })),
        }
    }
}

/// The copy is part of the result if the user has changed it.
fn edit(job: &Job, name: Option<&str>, run: &mut Run) -> (Answer, Option<Copy>) {
    let content = job.content.as_deref();
    let Ok(copy) = Copy::new(&job.folder, &job.path, name, content) else {
        return (Answer::Failed, None);
    };
    let failure = match run(&copy.file, &copy.empty) {
        Ended::Success => None,
        Ended::Failed => Some(Answer::Failed),
        Ended::Missing => Some(Answer::NoEditor),
    };
    match (failure, copy.read()) {
        // Without the file, there is nothing to save.
        (failure, Ok(new)) if new.is_none() || new == job.content => {
            (failure.unwrap_or(Answer::Unchanged), None)
        }
        (None, Ok(Some(new))) => (Answer::Changed(new), Some(copy)),
        // The user may still want it, for example if the window of the terminal was closed.
        (failure, _) => (failure.unwrap_or(Answer::Failed), Some(copy)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, sync::mpsc::channel};

    const CLAUDE: Shortcut = Shortcut {
        agent: "Claude",
        key: 'g',
        extension: "md",
        name: "hotdesk-claude",
    };

    const SECOND: Duration = Duration::from_secs(1);

    fn chooser(shortcut: Option<Shortcut>) -> Chooser {
        Chooser::new(shortcut, SECOND)
    }

    /// The title of a dialog, or what happens without one
    fn title(choose: Choose) -> String {
        match choose {
            Choose::Open(name) => format!("open {name}"),
            Choose::Ask(dialog) => dialog.title,
            Choose::Decline => "decline".to_owned(),
        }
    }

    #[test]
    fn only_the_shortcut_opens_a_file_without_a_question() {
        let pressed = Instant::now();
        let after = |time| pressed + time;
        let prompt = Path::new("/tmp/prompt.md");
        let ask = "Open this file in your editor?";
        let warning = "Claude unexpectedly opened a file after you pressed Ctrl+G:";
        for (shortcut, path, pressed, arrived, expected) in [
            (
                Some(CLAUDE),
                prompt,
                Some(pressed),
                after(SECOND),
                "open hotdesk-claude.md",
            ),
            (
                Some(CLAUDE),
                prompt,
                Some(pressed),
                after(3 * SECOND),
                "open hotdesk-claude.md",
            ),
            (Some(CLAUDE), prompt, Some(pressed), after(4 * SECOND), ask),
            (Some(CLAUDE), prompt, None, after(SECOND), ask),
            // It was there before the key.
            (Some(CLAUDE), prompt, Some(after(SECOND)), pressed, ask),
            (None, prompt, Some(pressed), after(SECOND), ask),
        ] {
            let choose = chooser(shortcut).choose(
                path,
                pressed,
                arrived,
                arrived.max(pressed.unwrap_or(arrived)),
            );
            assert_eq!(title(choose), expected, "{shortcut:?} {pressed:?}");
        }
        // The request came in time, but nobody could look at it until now.
        let now = after(600 * SECOND);
        let choose = chooser(Some(CLAUDE)).choose(prompt, Some(pressed), after(SECOND), now);
        assert_eq!(title(choose), ask);
        for name in ["build.sh", "prompt.md.sh", "md", ".md", "a.MD", "a.md "] {
            let path = Path::new("/a").join(name);
            let now = after(SECOND);
            let choose = chooser(Some(CLAUDE)).choose(&path, Some(pressed), now, now);
            let Choose::Ask(dialog) = choose else {
                panic!("{name}")
            };
            assert_eq!((dialog.title.as_str(), dialog.delay), (warning, 5 * SECOND));
            assert_eq!(dialog.subjects[0].name, path.to_str().unwrap());
        }
    }

    /// Answers every dialog with this. Without one, everything is allowed.
    struct Answers(Reply, Vec<String>);

    impl Screen for Answers {
        fn lend(&mut self, dialog: Option<&Dialog>, agreed: char, run: &mut dyn FnMut()) -> Reply {
            let reply = dialog.map_or(Reply::Chosen(agreed), |_| self.0);
            self.1.extend(dialog.map(|dialog| dialog.title.clone()));
            if reply == Reply::Chosen(agreed) {
                run();
            }
            reply
        }
    }

    /// The answer, and whether the user was asked
    fn react(
        chooser: &mut Chooser,
        reply: Reply,
        pressed: Option<Instant>,
        content: Option<&str>,
        run: &mut Run,
    ) -> (Answer, bool) {
        let folder = tempfile::tempdir().unwrap();
        let (jobs, waiting) = channel();
        let (answer, answered) = channel();
        jobs.send(Job {
            path: "/a/b.md".into(),
            content: content.map(|content| content.as_bytes().to_vec()),
            arrived: Instant::now(),
            folder: folder.path().to_owned(),
            answer,
        })
        .unwrap();
        let mut screen = Answers(reply, Vec::new());
        assert_eq!(
            chooser.react(&waiting, &mut screen, pressed, run) == Reply::Stopped,
            reply == Reply::Stopped
        );
        let (answer, copy) = answered.recv().unwrap();
        assert_eq!(folder.path().read_dir().unwrap().count(), copy.iter().len());
        if matches!(answer, Answer::Changed(_)) {
            assert!(copy.is_some());
        }
        (answer, !screen.1.is_empty())
    }

    #[test]
    fn answers() {
        let never = &mut |_: &Path, _: &Path| -> Ended { panic!("nobody has agreed") };
        for (reply, expected) in [
            (Reply::Declined, Answer::Declined),
            (Reply::Expired, Answer::Expired),
            (Reply::Impossible, Answer::UseVi),
            (Reply::Stopped, Answer::Declined),
        ] {
            let (answer, _) = react(&mut chooser(None), reply, None, Some("a"), never);
            assert_eq!(answer, expected);
        }
        let yes = Reply::Chosen('y');
        for (ended, expected) in [
            (Ended::Success, Answer::Unchanged),
            (Ended::Failed, Answer::Failed),
            (Ended::Missing, Answer::NoEditor),
        ] {
            for content in [Some("a"), None] {
                let run = &mut |file: &Path, empty: &Path| {
                    assert_eq!(fs::read_to_string(file).ok().as_deref(), content);
                    assert_eq!(empty.read_dir().unwrap().count(), 0);
                    ended
                };
                let (answer, _) = react(&mut chooser(None), yes, None, content, run);
                assert_eq!(answer, expected);
            }
        }
        for content in [Some("a"), None] {
            let run = &mut |file: &Path, _: &Path| {
                fs::write(file, "").unwrap();
                Ended::Success
            };
            let (answer, _) = react(&mut chooser(None), yes, None, content, run);
            assert_eq!(answer, Answer::Changed(Vec::new()));
        }
        // An error counts more than what was saved before.
        let run = &mut |file: &Path, _: &Path| {
            fs::write(file, "b").unwrap();
            Ended::Failed
        };
        let (answer, _) = react(&mut chooser(None), yes, None, Some("a"), run);
        assert_eq!(answer, Answer::Failed);
    }

    #[test]
    fn the_user_can_decline_everything_but_the_shortcut() {
        let mut chooser = chooser(Some(CLAUDE));
        let never = &mut |_: &Path, _: &Path| -> Ended { panic!("nobody has agreed") };
        let all = Reply::Chosen('d');
        let asked = react(&mut chooser, all, None, None, never);
        assert_eq!(asked, (Answer::Declined, true));
        let yes = Reply::Chosen('y');
        let not_asked = react(&mut chooser, yes, None, None, never);
        assert_eq!(not_asked, (Answer::Declined, false));
        let run = &mut |file: &Path, _: &Path| {
            assert_eq!(file.file_name().unwrap(), "hotdesk-claude.md");
            Ended::Success
        };
        let pressed = Some(Instant::now());
        let shortcut = react(&mut chooser, all, pressed, Some("a"), run);
        assert_eq!(shortcut, (Answer::Unchanged, false));
    }
}

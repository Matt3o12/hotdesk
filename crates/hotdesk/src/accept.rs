//! Whether the user has accepted what the files of the project say.
//!
//! An agent can write these files, and a repository from somebody else can contain anything. So nothing in them counts before
//! the user has seen it, see `specs/configuration/project-files.md`.

use std::{
    cmp::Reverse,
    env,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, bail, ensure};
use hotdesk_accepted::{Accepted, Answer, ago, now};
use hotdesk_access::Change;
use hotdesk_config::Written;
use hotdesk_folders::real;
use hotdesk_notice::{notice, notice_with, printable};
use hotdesk_repository::Repository;
use similar::{Algorithm, ChangeTag, capture_diff_slices};

use crate::{
    configuration::Configuration, owners::known_worktrees, project_files::ProjectFiles, projects,
    question::with_terminal, settings,
};

const OPTION: &str = "--accept-project-files";

/// With more lines or characters than this, some may already be out of sight.
const MANY_LINES: usize = 15;
const MANY_CHARACTERS: usize = 1200;

/// What the user has said about the settings of a project.
#[derive(Debug, Clone, PartialEq)]
enum Status {
    /// The answer is about the same settings.
    Accepted(Answer),
    /// There is no answer, and nothing to accept.
    NoFiles,
    /// There is no answer, but one for the same settings in another worktree.
    Elsewhere(PathBuf, Answer),
    /// The user has to decide. If there is an answer, it is about other settings.
    Unknown(Option<Answer>),
}

/// The place of a project among everything that was accepted
struct Project<'a> {
    accepted: Accepted,
    repository: Option<Repository>,
    folder: &'a Path,
    home: &'a Path,
}

pub fn accepted(state: &Path) -> Accepted {
    Accepted::new(state.join("accepted"))
}

impl<'a> Project<'a> {
    /// `folder` is that of the project, and free of links.
    fn new(folder: &'a Path, state: &Path, home: &'a Path) -> Result<Self> {
        Ok(Self {
            accepted: accepted(state),
            repository: Repository::open(folder)?,
            folder,
            home,
        })
    }

    /// Stands for all worktrees.
    fn identity(&self) -> &Path {
        let repository = self.repository.as_ref();
        repository.map_or(self.folder, Repository::main_worktree)
    }

    /// `accepted` is when the user has seen the settings.
    fn answer(&self, settings: &Written, accepted: u64) -> Answer {
        Answer {
            repository: self.identity().to_str().map(str::to_owned),
            accepted,
            settings: settings.clone(),
        }
    }

    fn status(&self, settings: &Written) -> Status {
        // Whatever repository Git names now, or an agent could make the folder look new.
        match self.accepted.read(self.folder) {
            Some(answer) if answer.settings == *settings => Status::Accepted(answer),
            Some(answer) => Status::Unknown(Some(answer)),
            None if settings.is_empty() => Status::NoFiles,
            None => self.elsewhere(settings).unwrap_or(Status::Unknown(None)),
        }
    }

    /// The answer for the same settings in another worktree. The one that was accepted last, if there are several
    fn elsewhere(&self, settings: &Written) -> Option<Status> {
        let repository = self.repository.as_ref()?;
        let main = self.identity();
        // If the list cannot be read or is too long, the user has to decide.
        let mut folders = known_worktrees(repository).ok()?;
        folders.push(main.to_owned());
        // Many entries can lead to the same folder.
        let mut folders: Vec<_> = folders.iter().map(|folder| real(folder)).collect();
        folders.sort();
        folders.dedup();
        let answers = folders.into_iter().filter_map(|folder| {
            let answer = self.accepted.read(&folder)?;
            let is_same = answer.repository.as_deref().map(Path::new) == Some(main)
                && answer.settings.moved(&folder, self.folder).as_ref() == Some(settings)
                && projects::is_worktree(&folder, main, self.home);
            is_same.then_some((folder, answer))
        });
        let (folder, answer) = answers.min_by_key(|(_, answer)| Reverse(answer.accepted))?;
        Some(Status::Elsewhere(folder, answer))
    }

    /// Returns whether the answer counts now. If it cannot be stored, it only counts for this session. That is an error if
    /// there is an earlier one, because that one would count again at the next start. `source` is where the answer comes from,
    /// if that is another folder.
    fn store(
        &self,
        earlier: Option<&Answer>,
        source: Option<(&Path, &Answer)>,
        answer: Answer,
    ) -> Result<bool> {
        let result = self.accepted.store(self.folder, earlier, source, answer);
        let problem = "cannot remember what you have accepted for the project";
        match result {
            Err(error) if earlier.is_none() => {
                notice(format!("{problem}: {error:#}"));
                Ok(true)
            }
            result => {
                result.with_context(|| format!("no session was started, because hotdesk {problem}"))
            }
        }
    }
}

/// Whether the user has accepted these files, for somebody who only wants to know. The text is missing if there is nothing
/// to accept.
pub struct Described {
    /// Whether a session would start without a question
    pub is_accepted: bool,
    pub text: Option<String>,
}

impl Described {
    pub fn new(files: &ProjectFiles, home: &Path) -> Result<Self> {
        let settings = files.written();
        let state = settings::state(home)?;
        check_place(&files.folder, &state, home)?;
        let project = Project::new(&files.folder, &state, home)?;
        let status = project.status(&settings);
        Ok(Self {
            is_accepted: !matches!(status, Status::Unknown(_)),
            text: status.describe(&settings, home),
        })
    }
}

impl Status {
    fn describe(&self, settings: &Written, home: &Path) -> Option<String> {
        match self {
            Self::NoFiles => None,
            Self::Accepted(_) if settings.is_empty() => None,
            Self::Accepted(answer) => Some(format!("accepted{}", when(answer))),
            Self::Elsewhere(folder, answer) => Some(format!(
                "accepted in {}{}, which the next session here takes over",
                short(folder, home),
                when(answer)
            )),
            Self::Unknown(None) => {
                Some("not accepted yet, so the next session asks you".to_owned())
            }
            Self::Unknown(Some(answer)) => Some(format!(
                "changed since you accepted them{}, so the next session asks you",
                when(answer)
            )),
        }
    }
}

/// Fails if the current folder is in one that was a project itself when the user gave an answer for it, but only belongs to
/// `project` now. An agent can delete the `.git` of a worktree inside its main worktree. The next VM would get everything of
/// the main one then, and what the user has accepted there.
fn check_place(project: &Path, state: &Path, home: &Path) -> Result<()> {
    let accepted = accepted(state);
    let current = real(&env::current_dir().context("cannot use the current folder")?);
    if !current.starts_with(project) {
        return Ok(());
    }
    let outer = short(project, home);
    for folder in current.ancestors().take_while(|folder| *folder != project) {
        let inner = short(folder, home);
        ensure!(
            accepted.read(folder).is_none(),
            "{inner} had answers of its own, but is now only a part of the project {outer}. This happens if its .git was \
             deleted, or if {outer} has become a repository. No session starts here until you restore the .git, or run \
             'hotdesk projects forget' in {inner} to make it a part of {outer}. If it is a worktree that Git still lists, \
             'git worktree repair' in {outer} restores the .git"
        );
    }
    Ok(())
}

/// Fails if the user does not accept the settings of the project. `is_accepted` says that an option has done that for this
/// session.
pub fn check(
    configuration: &Configuration,
    is_accepted: bool,
    state: &Path,
    home: &Path,
) -> Result<()> {
    let files = configuration.project();
    check_place(&files.folder, state, home)?;
    if is_accepted {
        return Ok(());
    }
    let settings = files.written();
    let project = Project::new(&files.folder, state, home)?;
    let shown = short(&files.folder, home);
    loop {
        // Another hotdesk can have stored something else after this. Everything starts again then.
        let is_stored = match project.status(&settings) {
            Status::Accepted(_) => return Ok(()),
            Status::NoFiles => {
                notice(format!(
                    "{shown} is new to hotdesk and has no project files. Only your global configuration applies."
                ));
                project.store(None, None, project.answer(&settings, now()))?
            }
            Status::Elsewhere(folder, earlier) => {
                let is_stored = project.store(
                    None,
                    Some((&folder, &earlier)),
                    project.answer(&settings, earlier.accepted),
                )?;
                if is_stored {
                    let message = format!(
                        "using the configuration that you accepted in {}{}",
                        short(&folder, home),
                        when(&earlier)
                    );
                    let Change { new, .. } = configuration.change(None, &settings)?;
                    let mut lines = Vec::new();
                    if !new.is_empty() {
                        lines.push("With it, the VM gets access to more:".to_owned());
                        lines.extend(new.iter().map(|new| format!("  new  {}", new.show(home))));
                    }
                    notice_with(message, &lines);
                }
                is_stored
            }
            Status::Unknown(earlier) => {
                let question = question(configuration, &settings, earlier.as_ref(), home)?;
                ask(&question, configuration)?;
                project.store(earlier.as_ref(), None, project.answer(&settings, now()))?
            }
        };
        if is_stored {
            return Ok(());
        }
        notice("another hotdesk has changed in the meantime what is accepted here");
    }
}

/// Fails unless the user says yes.
fn ask(question: &[String], configuration: &Configuration) -> Result<()> {
    let files = configuration.project();
    let answer = with_terminal(|terminal| terminal.review(question, "Use this configuration?"));
    let Some(answer) = answer else {
        let title = question.first().map_or("", String::as_str);
        bail!(
            "{title}, and there is no terminal to ask in. Start hotdesk in a terminal to decide about it, or accept it for \
             only one session with '{OPTION}'. 'hotdesk config' shows it"
        );
    };
    ensure!(
        answer?,
        "no session was started, because you have not accepted the configuration. You can change {}, or switch a setting \
         off in {}, for example with 'NAME = false'",
        files
            .names(|path| path.display().to_string())
            .unwrap_or_else(|| "the project files".to_owned()),
        files.own_file()
    );
    Ok(())
}

/// Everything that the user has to know, one line each. What matters most is at the end.
fn question(
    configuration: &Configuration,
    settings: &Written,
    earlier: Option<&Answer>,
    home: &Path,
) -> Result<Vec<String>> {
    let files = configuration.project();
    let project = short(&files.folder, home);
    // One from another version of hotdesk can have settings that this one does not know.
    let known = earlier.filter(|answer| answer.settings.layer().is_ok());
    let title = match known {
        None => format!("{project} is new to hotdesk and has a configuration"),
        Some(answer) if answer.settings.is_empty() => format!(
            "{project} has a configuration now, which it did not have{}",
            when(answer)
        ),
        Some(answer) => format!(
            "the configuration of {project} has changed since you accepted it{}",
            when(answer)
        ),
    };
    let names = files.names(|path| short(path, home));
    let names = names.unwrap_or_else(|| "there are no project files any more".to_owned());
    let mut lines = vec![title, format!("({names}):"), String::new()];

    let new = entries(&settings.lines(home));
    let has_earlier = known.is_some_and(|answer| !answer.settings.is_empty());
    let what = if let Some(answer) = known.filter(|_| has_earlier) {
        lines.extend(difference(&entries(&answer.settings.lines(home)), &new));
        "change"
    } else {
        lines.extend(all(new));
        "configuration"
    };
    lines.push(String::new());

    let Change { gone, new } =
        configuration.change(known.map(|answer| &answer.settings), settings)?;
    if !gone.is_empty() {
        lines.push(format!("With this {what}, the VM gets access to less:"));
        let gone = gone.iter();
        lines.extend(gone.map(|gone| format!("  gone  {}", gone.show(home))));
    }
    match (gone.is_empty(), new.is_empty()) {
        (true, false) => lines.push(format!("With this {what}, the VM gets access to more:")),
        (false, false) => lines.push("It also gets access to more:".to_owned()),
        (true, true) => lines.push(format!(
            "With this {what}, the VM gets access to nothing more."
        )),
        (false, true) => {}
    }
    let new: Vec<_> = new
        .iter()
        .map(|new| format!("  new  {}", new.show(home)))
        .collect();
    let count = new.len();
    let is_long = count > MANY_LINES
        || new.iter().map(|line| line.chars().count()).sum::<usize>() > MANY_CHARACTERS;
    lines.extend(new);
    if is_long {
        lines.push(format!(
            "THIS LIST IS LONG: {count} new. Scroll up to see all of it."
        ));
    }
    lines.push(String::new());
    Ok(lines)
}

/// A setting together with its section, so that the same line in two sections is not taken for the same setting
#[derive(Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
struct Entry {
    section: String,
    text: String,
}

fn entries(lines: &[String]) -> Vec<Entry> {
    let mut section = String::new();
    let mut entries = Vec::new();
    for line in lines {
        // The name of a setting never starts like this.
        if line.starts_with('[') {
            section.clone_from(line);
        } else {
            entries.push(Entry {
                section: section.clone(),
                text: line.clone(),
            });
        }
    }
    entries
}

fn all(entries: Vec<Entry>) -> Vec<String> {
    in_sections(entries.into_iter().map(|entry| (' ', entry)))
}

/// Only what differs
fn difference(old: &[Entry], new: &[Entry]) -> Vec<String> {
    let parts = capture_diff_slices(Algorithm::Myers, old, new);
    let changes = parts.iter().flat_map(|part| part.iter_changes(old, new));
    let changes = changes.filter_map(|change| {
        let sign = match change.tag() {
            ChangeTag::Equal => return None,
            ChangeTag::Delete => '-',
            ChangeTag::Insert => '+',
        };
        Some((sign, change.value()))
    });
    // Otherwise, a section could come twice, or something without a section after another one.
    let mut changes: Vec<_> = changes.collect();
    changes.sort_by(|(_, a), (_, b)| a.section.cmp(&b.section));
    in_sections(changes.into_iter())
}

fn in_sections(entries: impl Iterator<Item = (char, Entry)>) -> Vec<String> {
    let mut lines = Vec::new();
    let mut last = String::new();
    for (sign, Entry { section, text }) in entries {
        if section != last {
            lines.push(format!("    {section}"));
            last = section;
        }
        lines.push(format!("  {sign} {text}"));
    }
    lines
}

/// With `~` for the home folder
pub fn short(path: &Path, home: &Path) -> String {
    let path = match path.strip_prefix(home) {
        Ok(rest) if rest.as_os_str().is_empty() => "~".into(),
        Ok(rest) => Path::new("~").join(rest),
        Err(_) => path.to_owned(),
    };
    printable(&path.display().to_string())
}

/// Nothing if the clock was wrong
fn when(answer: &Answer) -> String {
    let ago = ago(answer.accepted, now());
    ago.map_or_else(String::new, |ago| format!(" {ago}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(text: &str) -> Vec<Entry> {
        entries(&text.lines().map(str::to_owned).collect::<Vec<_>>())
    }

    #[test]
    fn a_difference_names_its_section() {
        let old = lines("memory = \"8G\"\n[caches]\na = \"x\"\n[mounts]\na = \"x\"\nb = false");
        let new =
            lines("cpus = 2\nmemory = \"8G\"\n[env]\na = \"x\"\n[mounts]\na = \"x\"\nb = \"y\"");
        assert_eq!(
            difference(&old, &new),
            [
                "  + cpus = 2",
                "    [caches]",
                "  - a = \"x\"",
                "    [env]",
                "  + a = \"x\"",
                "    [mounts]",
                "  - b = false",
                "  + b = \"y\"",
            ]
        );
        assert_eq!(difference(&new, &new), Vec::<String>::new());
    }

    #[test]
    fn everything_is_shown_the_first_time() {
        let text = "memory = \"8G\"\n[env]\n\"[a]\" = \"x\"";
        assert_eq!(
            all(lines(text)),
            ["    memory = \"8G\"", "    [env]", "    \"[a]\" = \"x\""]
        );
    }

    #[test]
    fn paths_are_short_and_visible() {
        let home = Path::new("/home/me");
        for (path, expected) in [
            ("/home/me", "~"),
            ("/home/me/a", "~/a"),
            ("/home/meyer", "/home/meyer"),
            ("/a\x1b", "/a\\u{1b}"),
        ] {
            assert_eq!(short(Path::new(path), home), expected);
        }
    }
}

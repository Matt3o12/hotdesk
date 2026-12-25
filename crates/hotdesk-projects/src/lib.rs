//! Decides to which groups a project belongs, and whether a profile may start there.
//!
//! This protects a project from being sent to the wrong account. If something is not clear, the stricter answer
//! counts.

mod answers;

use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
};

use anyhow::{Result, ensure};
use hotdesk_config::Limits;

pub use crate::answers::Answers;

/// All folders that a session in one of them has to do with. The paths are free of links.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Project {
    /// Each needs a group of its own, because an agent can connect folders that have nothing to do with each other.
    pub folders: Vec<PathBuf>,
    /// Those whose answer also counts for what is inside them. Only folders that the project really belongs to.
    pub covering: Vec<PathBuf>,
    /// Those that only count if their group is known. Nobody is asked about them.
    pub others: Vec<PathBuf>,
}

impl Project {
    /// Those of these folders that need an answer of their own. It also counts for the others.
    pub fn without_covered<'a>(&self, folders: &[&'a Path]) -> Vec<&'a Path> {
        let is_covered = |folder: &Path| {
            folders.iter().any(|outer| {
                folder != *outer
                    && folder.starts_with(outer)
                    && self.covering.iter().any(|other| other == outer)
            })
        };
        let folders = folders.iter().filter(|folder| !is_covered(folder));
        folders.copied().collect()
    }
}

/// Why a folder belongs to a group.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Reason {
    pub group: String,
    pub folder: PathBuf,
    /// The user has answered this. Otherwise, the configuration says so.
    pub is_answer: bool,
}

/// What a profile may do in a group.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    Allowed,
    /// Only if the user agrees each time
    Ask,
    Refused,
}

/// What is known about all projects.
#[derive(Debug)]
pub struct Groups {
    /// From the configuration, without links
    assigned: BTreeMap<PathBuf, String>,
    answers: BTreeMap<PathBuf, String>,
}

impl Groups {
    /// `real` resolves links.
    pub fn new(
        groups: &BTreeMap<String, Vec<PathBuf>>,
        answers: BTreeMap<PathBuf, String>,
        real: impl Fn(&Path) -> PathBuf,
    ) -> Result<Self> {
        let mut assigned = BTreeMap::<PathBuf, String>::new();
        for (group, folders) in groups {
            for folder in folders {
                let earlier = assigned.insert(real(folder), group.clone());
                ensure!(
                    earlier.as_ref().is_none_or(|earlier| earlier == group),
                    "{} is in the project groups '{}' and '{group}'",
                    folder.display(),
                    earlier.unwrap_or_default()
                );
            }
        }
        Ok(Self { assigned, answers })
    }

    /// The innermost folder of the configuration that contains this one.
    pub fn assigned(&self, folder: &Path) -> Option<Reason> {
        folder.ancestors().find_map(|folder| {
            Some(Reason {
                group: self.assigned.get(folder)?.clone(),
                folder: folder.to_owned(),
                is_answer: false,
            })
        })
    }

    /// Decides about a single folder, whatever the others say. The configuration comes first, then the answer for
    /// the folder itself.
    fn decide(&self, folder: &Path, project: &Project) -> Option<Reason> {
        self.assigned(folder).or_else(|| {
            folder.ancestors().find_map(|outer| {
                let counts = outer == folder || project.covering.iter().any(|other| other == outer);
                let group = self.answers.get(outer).filter(|_| counts)?;
                Some(Reason {
                    group: group.clone(),
                    folder: outer.to_owned(),
                    is_answer: true,
                })
            })
        })
    }

    /// The folders of a project whose group nobody knows.
    pub fn unknown<'a>(&self, project: &'a Project) -> Vec<&'a Path> {
        let mut unknown = Vec::new();
        for folder in project.folders.iter().map(PathBuf::as_path) {
            if !unknown.contains(&folder) && self.decide(folder, project).is_none() {
                unknown.push(folder);
            }
        }
        unknown
    }

    /// All groups of a project as far as they are known: those of its folders, and those of what is inside them. A
    /// profile has to be allowed in each.
    pub fn reasons(&self, project: &Project) -> Vec<Reason> {
        let folders = || project.folders.iter().chain(&project.others);
        let mut reasons: BTreeSet<_> = folders()
            .filter_map(|folder| self.decide(folder, project))
            .collect();
        let is_inside = |folder: &Path| folders().any(|outer| folder.starts_with(outer));
        reasons.extend(self.all().filter(|reason| is_inside(&reason.folder)));
        reasons.into_iter().collect()
    }

    /// Everything that counts. An answer for a folder that the configuration assigns has no effect.
    pub fn all(&self) -> impl Iterator<Item = Reason> {
        let reason = |is_answer| {
            move |(folder, group): (&PathBuf, &String)| Reason {
                group: group.clone(),
                folder: folder.clone(),
                is_answer,
            }
        };
        let answers = self.answers.iter().map(reason(true));
        let answers = answers.filter(|answer| self.assigned(&answer.folder).is_none());
        self.assigned.iter().map(reason(false)).chain(answers)
    }

    /// The answers that have no effect, each with the reason of the configuration.
    pub fn overridden(&self) -> impl Iterator<Item = (Reason, Reason)> {
        self.answers.iter().filter_map(|(folder, group)| {
            let answer = Reason {
                group: group.clone(),
                folder: folder.clone(),
                is_answer: true,
            };
            Some((answer, self.assigned(folder)?))
        })
    }

    /// Replaces all answers with what was read later.
    pub fn update(&mut self, answers: BTreeMap<PathBuf, String>) {
        self.answers = answers;
    }
}

pub fn verdict(limits: &Limits, group: &str) -> Verdict {
    let contains = |groups: &[String]| groups.iter().any(|other| other == group);
    if contains(&limits.ask_in) {
        Verdict::Ask
    } else if contains(&limits.allowed_in) {
        Verdict::Allowed
    } else {
        Verdict::Refused
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn groups(assigned: &[(&str, &[&str])], answers: &[(&str, &str)]) -> Result<Groups> {
        let assigned = assigned.iter().map(|(group, folders)| {
            let folders = folders.iter().map(PathBuf::from).collect();
            ((*group).to_owned(), folders)
        });
        let answers = answers
            .iter()
            .map(|(folder, group)| (folder.into(), (*group).to_owned()));
        // Stands for resolving links
        let real = |path: &Path| match path.strip_prefix("/link") {
            Ok(rest) => Path::new("/dev/work").join(rest),
            Err(_) => path.to_owned(),
        };
        Groups::new(&assigned.collect(), answers.collect(), real)
    }

    fn example() -> Groups {
        let assigned: &[(&str, &[&str])] = &[
            ("personal", &["/dev/personal", "/dev/work/own"]),
            ("work", &["/link", "/dev/personal/client"]),
        ];
        let answers = [
            ("/tmp/a", "work"),
            ("/tmp/b", "personal"),
            // Without effect
            ("/dev/work/x", "personal"),
        ];
        groups(assigned, &answers).unwrap()
    }

    fn project(folders: &[&str]) -> Project {
        let folders: Vec<_> = folders.iter().map(PathBuf::from).collect();
        Project {
            covering: folders.first().cloned().into_iter().collect(),
            folders,
            others: Vec::new(),
        }
    }

    const NOTHING: [PathBuf; 0] = [];

    fn unknown(folders: &[&str]) -> Vec<PathBuf> {
        let project = project(folders);
        let unknown = example().unknown(&project).into_iter();
        unknown.map(Path::to_owned).collect()
    }

    fn found(folders: &[&str]) -> Vec<String> {
        let reasons = example().reasons(&project(folders));
        let text = |reason: Reason| {
            let mark = if reason.is_answer { " (answer)" } else { "" };
            format!("{} {}{mark}", reason.group, reason.folder.display())
        };
        reasons.into_iter().map(text).collect()
    }

    #[test]
    fn the_innermost_folder_decides() {
        for (folder, expected) in [
            ("/dev/work/a/b", "work /dev/work"),
            ("/dev/work/x", "work /dev/work"),
            ("/dev/work/own/a", "personal /dev/work/own"),
            ("/dev/personal/client/a", "work /dev/personal/client"),
        ] {
            assert_eq!(found(&[folder]), [expected], "{folder}");
            assert_eq!(unknown(&[folder]), NOTHING);
        }
    }

    #[test]
    fn answers_only_count_for_the_same_project() {
        assert_eq!(found(&["/tmp/a"]), ["work /tmp/a (answer)"]);
        for folder in ["/tmp/a/b", "/tmp/ab", "/dev/other", "/dev/workshop"] {
            assert_eq!(found(&[folder]), [""; 0], "{folder}");
            assert_eq!(unknown(&[folder]), [PathBuf::from(folder)]);
        }
    }

    #[test]
    fn every_folder_is_decided_by_itself() {
        // Whatever the configuration says about one worktree, the others keep their answers.
        let folders = ["/tmp/a", "/dev/personal/tree"];
        assert_eq!(
            found(&folders),
            ["personal /dev/personal", "work /tmp/a (answer)"]
        );
        assert_eq!(unknown(&folders), NOTHING);
        for folders in [
            ["/tmp/new", "/dev/personal/tree"],
            ["/dev/personal/tree", "/tmp/new"],
            ["/tmp/b", "/tmp/new"],
        ] {
            assert_eq!(unknown(&folders), [Path::new("/tmp/new")], "{folders:?}");
        }
    }

    #[test]
    fn an_answer_covers_what_belongs_to_the_project() {
        assert_eq!(
            found(&["/tmp/b", "/tmp/b/tree"]),
            ["personal /tmp/b (answer)"]
        );
        assert_eq!(unknown(&["/tmp/b", "/tmp/b/tree"]), NOTHING);
        // The project does not belong to it, but only refers to it.
        let folders = ["/tmp/b/c", "/tmp/b"];
        assert_eq!(unknown(&folders), [Path::new("/tmp/b/c")]);
        // If nobody knows about both, a single answer is enough in the same cases.
        let answers = |folders: &[&str]| {
            let project = project(folders);
            let unknown = example().unknown(&project);
            let answers = project.without_covered(&unknown);
            (unknown.len(), answers.len())
        };
        assert_eq!(answers(&["/tmp/new", "/tmp/new/tree", "/tmp/new"]), (2, 1));
        assert_eq!(answers(&["/tmp/new/tree", "/tmp/new"]), (2, 2));
        assert_eq!(answers(&["/tmp/new", "/tmp/newer"]), (2, 2));
    }

    #[test]
    fn what_a_project_contains_counts() {
        assert_eq!(
            found(&["/dev/personal"]),
            ["personal /dev/personal", "work /dev/personal/client"]
        );
        assert_eq!(
            found(&["/tmp"]),
            ["personal /tmp/b (answer)", "work /tmp/a (answer)"]
        );
        // But nobody knows about the rest of it.
        assert_eq!(unknown(&["/tmp"]), [Path::new("/tmp")]);
    }

    #[test]
    fn other_folders_only_count_if_they_are_known() {
        let mut project = project(&["/dev/personal/a"]);
        project.others = ["/tmp/new", "/tmp/a", "/dev/work/tree"]
            .map(PathBuf::from)
            .into();
        assert_eq!(example().unknown(&project), NOTHING);
        let reasons = example().reasons(&project).into_iter();
        let folders: Vec<_> = reasons.map(|reason| reason.folder).collect();
        assert_eq!(
            folders,
            ["/dev/personal", "/dev/work", "/tmp/a"].map(PathBuf::from)
        );
    }

    #[test]
    fn answers_without_effect_are_known() {
        let example = example();
        let overridden: Vec<_> = example.overridden().collect();
        let [(answer, reason)] = overridden.as_slice() else {
            panic!("{overridden:?}");
        };
        assert_eq!(
            (answer.group.as_str(), reason.group.as_str()),
            ("personal", "work")
        );
        assert_eq!(answer.folder, Path::new("/dev/work/x"));
    }

    #[test]
    fn a_folder_has_one_group() {
        assert!(groups(&[("a", &["/link"]), ("b", &["/dev/work"])], &[]).is_err());
        assert!(groups(&[("a", &["/link", "/dev/work"])], &[]).is_ok());
    }

    #[test]
    fn a_profile_starts_only_where_it_may() {
        let limits = Limits {
            allowed_in: vec!["work".to_owned()],
            ask_in: vec!["personal".to_owned()],
        };
        assert_eq!(verdict(&limits, "work"), Verdict::Allowed);
        assert_eq!(verdict(&limits, "personal"), Verdict::Ask);
        for other in ["", "Work", "gone"] {
            assert_eq!(verdict(&limits, other), Verdict::Refused);
        }
    }
}

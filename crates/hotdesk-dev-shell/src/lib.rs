//! Finds the dev shell of a project, and tells whether a prepared one still fits.
//!
//! The flake is not trusted. Nothing here evaluates it: that happens in a VM, with the scripts next to
//! this file. The host only compares files.
//!
//! A shell depends on all files that Nix has read for it, which the VM reports. Some things can change
//! a shell without reading a file. Of these, a new file for Nix, a new `flake.lock` and new names in
//! folders that Nix has listed are noticed too. What remains is a flake that asks whether a certain
//! other file exists.
//!
//! A flake on a server is different: only the VM downloads it. It says which commit that was, and nothing changes until
//! the user asks for a newer one, see [`Origin`].

mod folder;
mod origin;
mod source;

use std::{
    env::consts::ARCH,
    ffi::OsString,
    fs,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, bail, ensure};
use hotdesk_repository::{Commit, Git, Repository, Version, project};
use hotdesk_rules::{Access, File, Mount, Rule};
use serde::{Deserialize, Serialize};
use tracing::debug;

use crate::source::{Parts, Source};
pub use crate::{origin::Origin, source::Copying};
pub use hotdesk_config::Choice;
use hotdesk_config::Query;
use hotdesk_stored::Owner;

const FLAKE: &str = "flake.nix";

const PREPARE: &str = include_str!("prepare.sh");
const ENTER: &str = include_str!("enter.sh");

/// Every login shell reads this.
const PROFILE: &str = "/etc/profile.d/hotdesk-dev-shell.sh";

/// Tells the script which variables a shell can change.
const VARIABLES: &str = "/etc/hotdesk/variables";

/// Variables that a shell can always change, unless the user has set them.
const OPEN: &[&str] = &["XDG_DATA_DIRS", "LANG", "EDITOR"];

/// Folder for what the VM needs while it prepares a shell.
const INPUT: &str = "/run/hotdesk/shell";

/// Where the VM leaves what [`Flake::describe`] needs.
pub const RESULT: &str = "/run/hotdesk/shell/result.json";

/// If more files than this decide about a shell, it is probably built from the whole project.
const MANY_FILES: usize = 200;

/// A report with more than this makes no sense, and every start would have to compare it.
const MAX_PARTS: usize = 100_000;

#[derive(Debug)]
pub enum Found {
    Nothing,
    /// There is a flake, but Git does not know it, so Nix would not find it.
    Unknown(PathBuf),
    Flake(Box<Flake>),
}

/// A flake with a dev shell, or maybe without one.
#[derive(Debug)]
pub struct Flake {
    /// Only sessions of the same project can use what was prepared for it. This is the same folder for all
    /// worktrees of a repository. An agent in one of them can already change what happens in the others
    /// through the Git folder that they share. No session can change a flake on a server, so everybody with the same
    /// address shares it.
    pub owner: Owner,
    /// The folder with `flake.nix`, or the address, for the user
    pub place: String,
    source: Place,
    wanted: Wanted,
}

#[derive(Debug)]
enum Place {
    Folder(Source),
    Address(String),
}

/// What is known after a shell was prepared
pub struct Described {
    /// To store with the disk
    pub info: Vec<u8>,
    pub shell: Shell,
    /// Only for a flake on a server
    pub origin: Option<Origin>,
}

/// What the user has asked for. It tells the shells of a project apart, and several versions of the same one can be
/// prepared.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Wanted {
    /// The one with `flake.nix`, inside the source
    folder: String,
    name: Option<String>,
    #[serde(rename = "ref")]
    reference: Option<String>,
    rev: Option<String>,
}

/// The shell on a prepared disk.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Shell {
    /// Nothing if the flake has no shell.
    #[serde(rename = "shell")]
    pub name: Option<String>,
    /// Paths of its programs in the VM
    pub programs: Vec<String>,
}

/// What the VM reports. It ran nothing but Nix, but a flake can have an influence on that. Paths are
/// only used to compare files of the source.
#[derive(Debug, Serialize, Deserialize)]
struct Report {
    shell: Option<String>,
    programs: Vec<String>,
    /// The files that Nix has read
    files: Vec<PathBuf>,
    /// The links that it has followed
    links: Vec<PathBuf>,
    /// The folders that it has listed
    folders: Vec<PathBuf>,
    /// Only for a flake on a server
    #[serde(default, skip_serializing_if = "Option::is_none")]
    origin: Option<Origin>,
}

/// Everything that is known about a prepared shell. `hotdesk-shell-disk` has a version that has to change with it.
#[derive(Debug, Serialize, Deserialize)]
struct Info {
    /// What Nix calls the system of the VM
    system: String,
    #[serde(flatten)]
    wanted: Wanted,
    /// The commit that everything comes from, or nothing if it was the files of the user
    commit: Option<String>,
    /// Where it was prepared
    worktree: String,
    #[serde(flatten)]
    report: Report,
    /// What the files, links and folders were like
    state: String,
}

/// Finds the flake that the user has chosen, or that of the project. It is fine if the project has none. The
/// folder of a choice has to be absolute. `check` fails if a VM must not see a folder, and otherwise returns it without links.
pub fn find(
    choice: &Choice,
    current_project: &Path,
    home: &Path,
    git: &Git,
    check: &dyn Fn(&Path) -> Result<PathBuf>,
) -> Result<Found> {
    let (folder, name, query) = match choice {
        Choice::None => return Ok(Found::Nothing),
        Choice::Project => (None, None, Query::default()),
        Choice::Remote { address, name } => {
            return Ok(Found::Flake(Box::new(Flake {
                owner: Owner::Address(address.clone()),
                place: choice.to_string(),
                source: Place::Address(address.clone()),
                wanted: Wanted {
                    folder: String::new(),
                    name: name.clone(),
                    reference: None,
                    rev: None,
                },
            })));
        }
        Choice::Named {
            folder,
            name,
            query,
            ..
        } => (folder.as_deref(), name.clone(), query.clone()),
    };
    let folder = match folder {
        Some(folder) => check(folder).context("cannot use the folder of the dev shell")?,
        None => current_project.to_owned(),
    };
    let place = match &query.dir {
        Some(dir) => folder.join(dir),
        None => folder.clone(),
    };
    let flake = place.join(FLAKE);
    if !query.has_commit() && fs::symlink_metadata(&flake).is_err() {
        ensure!(
            *choice == Choice::Project,
            "there is no dev shell in {}, because {}{}",
            place.display(),
            if place.exists() {
                format!("it has no {FLAKE}")
            } else {
                "it does not exist".to_owned()
            },
            choice.hint(current_project)
        );
        return Ok(Found::Nothing);
    }

    // If the whole home folder is in Git, nothing outside of this folder may get into a VM.
    let home = fs::canonicalize(home).unwrap_or_else(|_| home.to_owned());
    let root = project(&folder, &home);
    // The project was found out earlier, maybe before a question. If it has become a part of another one since then,
    // the VM would get the files of that one.
    ensure!(
        !folder.starts_with(current_project) || root.starts_with(current_project),
        "the project of the dev shell has changed while hotdesk was starting: {} is a part of {} now",
        current_project.display(),
        root.display()
    );
    // This can be a folder above the one that the user has named.
    let checked = check(root).context("cannot use the repository of the dev shell")?;
    ensure!(
        checked == root,
        "{} is changing at the moment",
        root.display()
    );
    let repository = Repository::open(root)?;
    let project = repository
        .as_ref()
        .map_or(root, Repository::main_worktree)
        .to_owned();
    let source = source(root, repository.as_ref(), &query, git)
        .with_context(|| format!("cannot use the files in {}", root.display()))?;
    let inside = place.strip_prefix(root)?;
    if !source.has(&inside.join(FLAKE)) {
        if let Some(commit) = source.commit() {
            bail!(
                "there is no dev shell in the commit {commit} of {}, because it has no {}",
                root.display(),
                inside.join(FLAKE).display()
            );
        }
        if *choice != Choice::Project {
            bail!("{}", unknown(&flake));
        }
        return Ok(Found::Unknown(flake));
    }
    let inside = inside
        .to_str()
        .with_context(|| format!("Nix cannot use the path {}", folder.display()))?
        .to_owned();
    Ok(Found::Flake(Box::new(Flake {
        owner: Owner::Project(project),
        place: place.display().to_string(),
        source: Place::Folder(source),
        wanted: Wanted {
            folder: inside,
            name,
            reference: query.reference,
            rev: query.rev,
        },
    })))
}

/// The files that belong to a flake.
fn source(
    root: &Path,
    repository: Option<&Repository>,
    query: &Query,
    git: &Git,
) -> Result<Source> {
    let version = match query {
        Query { rev: Some(rev), .. } => Version::Hash(rev),
        Query {
            reference: Some(name),
            ..
        } => Version::Reference(name),
        _ => {
            let files = match repository {
                Some(_) => Some(git.files_in(root)?.values()?),
                None => None,
            };
            return Source::new(root.to_owned(), files);
        }
    };
    let repository = repository.context("'ref' and 'rev' only work in a Git repository")?;
    Source::of_commit(root.to_owned(), Commit::find(git, repository, version)?)
}

/// Why a flake is not used.
pub fn unknown(flake: &Path) -> String {
    format!(
        "{} is not used, because Git does not know it, and Nix only sees files that Git knows. 'git \
         add --intent-to-add' changes that",
        flake.display()
    )
}

impl Flake {
    /// The shell that was prepared earlier, if everything that decides about it is still the same. `origin` is what is
    /// stored for a flake on a server. Fails soon after `stopped` returns true.
    pub fn fits(
        &self,
        info: &[u8],
        origin: Option<&Origin>,
        stopped: &dyn Fn() -> bool,
    ) -> Result<Option<Shell>> {
        let not_used = |reason| debug!("a dev shell from before is not used, because {reason}");
        let Ok(info) = serde_json::from_slice::<Info>(info) else {
            not_used("another version of hotdesk has prepared it");
            return Ok(None);
        };
        if info.system != system() {
            not_used("it is for another processor");
        } else if info.wanted.folder != self.wanted.folder || info.wanted.name != self.wanted.name {
            not_used("it is another one of the project");
        } else if !match &self.source {
            Place::Folder(source) => self.is_same_version(source, &info, stopped)?,
            Place::Address(_) => origin.is_some() && info.report.origin.as_ref() == origin,
        } {
            not_used("something has changed that decides about it");
        } else {
            return Ok(Some(info.report.into()));
        }
        Ok(None)
    }

    /// What was prepared from an earlier version of the same shell, for somebody who does without the current one, and
    /// where that was. Nothing can stand for a commit that the user has named, or that is stored for an address.
    pub fn earlier(&self, info: &[u8]) -> Option<(Shell, String)> {
        let info: Info = serde_json::from_slice(info).ok()?;
        let is_usable = info.system == system()
            && info.wanted == self.wanted
            && self.wanted.rev.is_none()
            && matches!(self.source, Place::Folder(_))
            // Without one, the flake may have a shell by now.
            && info.report.shell.is_some();
        is_usable.then(|| (info.report.into(), info.worktree))
    }

    /// Whether this describes a version of the same shell, which can have much in common with the one that is needed.
    pub fn is_same_shell(&self, info: &[u8]) -> bool {
        wanted(info).as_ref() == Some(&self.wanted)
    }

    fn is_same_version(
        &self,
        source: &Source,
        info: &Info,
        stopped: &dyn Fn() -> bool,
    ) -> Result<bool> {
        let commit = source.commit();
        if commit.is_some() && commit == info.commit.as_deref() {
            return Ok(true);
        }
        // A branch can move without a change of its shell, and another one can have the same. Nothing else can stand
        // for a commit that the user has named, and what comes from a commit does not stand for the user's files.
        let is_comparable = commit.is_some() == info.commit.is_some()
            && (commit.is_none() || self.wanted.can_move());
        Ok(is_comparable && info.state == source.state(info.report.parts(), false, stopped)?)
    }

    /// Copies the flake to an empty folder without links on the way, from which a VM can prepare the
    /// shell. It gets nothing else of the host. Returns how many files are not in the copy, because
    /// another one has almost the same name. There is nothing to copy for a flake on a server.
    pub fn copy_to(&self, folder: &Path, copying: &Copying) -> Result<usize> {
        let Place::Folder(source) = &self.source else {
            return Ok(0);
        };
        source
            .copy_to(folder, copying)
            .with_context(|| format!("cannot copy the flake in {}", self.place))
    }

    /// What the VM that prepares the shell receives. `copy` is a folder without links.
    pub fn rules(&self, copy: PathBuf) -> Vec<Rule> {
        let input = Path::new(INPUT);
        let mut rules = vec![
            Rule::File(File::new(input.join("prepare"), PREPARE)),
            Rule::Variable("LANG".to_owned(), "C.UTF-8".into()),
        ];
        if matches!(self.source, Place::Folder(_)) {
            rules.push(Rule::Mount(Mount {
                source: copy,
                target: input.join("source"),
                access: Access::ReadOnly,
            }));
        }
        rules.extend(hotdesk_shell_disk::write());
        rules
    }

    /// The command that prepares the shell. Without an origin, a flake on a server is the newest one.
    pub fn command(&self, origin: Option<&Origin>) -> Vec<OsString> {
        let script = Path::new(INPUT).join("prepare");
        let name = self.wanted.name.as_deref().unwrap_or_default();
        vec![
            "bash".into(),
            script.into(),
            self.wanted.folder.as_str().into(),
            name.into(),
            match &self.source {
                Place::Folder(_) => OsString::new(),
                Place::Address(address) => origin.map_or(address.as_str(), Origin::resolved).into(),
            },
        ]
    }

    /// Turns what the VM has left in [`RESULT`] into what has to be stored with the disk. The project
    /// may have changed in the meantime, so this depends on the copy that the VM has used. `origin` is what
    /// [`Flake::command`] got.
    pub fn describe(
        &self,
        copy: &Path,
        origin: Option<&Origin>,
        result: &[u8],
        stopped: &dyn Fn() -> bool,
    ) -> Result<Described> {
        let mut report: Report =
            serde_json::from_slice(result).context("the VM has not described the dev shell")?;
        ensure!(
            report.files.len() + report.links.len() + report.folders.len() <= MAX_PARTS
                && report.programs.len() <= MAX_PARTS,
            "the dev shell depends on too many files"
        );
        let (commit, worktree, state) = match &self.source {
            Place::Folder(source) => {
                report.origin = None;
                (
                    source.commit().map(str::to_owned),
                    source.root().display().to_string(),
                    source.at(copy).state(report.parts(), true, stopped)?,
                )
            }
            Place::Address(address) => {
                let new = report.origin.as_ref();
                let new = new.context("the VM has not said where the flake comes from")?;
                new.check()?;
                if let Some(origin) = origin {
                    ensure!(
                        new.is_same_commit(origin),
                        "the server has sent another commit"
                    );
                    // The address of the same commit can be written differently.
                    report.origin = Some(origin.clone());
                }
                (None, address.clone(), String::new())
            }
        };
        let info = Info {
            system: system(),
            wanted: self.wanted.clone(),
            commit,
            // Only for the user
            worktree,
            state,
            report,
        };
        Ok(Described {
            info: serde_json::to_vec(&info)?,
            origin: info.report.origin.clone(),
            shell: info.report.into(),
        })
    }
}

impl Wanted {
    /// Whether a branch or a tag was named, which can move
    fn can_move(&self) -> bool {
        self.reference.is_some() && self.rev.is_none()
    }
}

/// Which shell this describes. Nothing if it is damaged.
pub fn wanted(info: &[u8]) -> Option<Wanted> {
    let info: Info = serde_json::from_slice(info).ok()?;
    Some(info.wanted)
}

/// How many files decide about a stored shell, if these are so many that it is prepared again after
/// almost every change.
pub fn many_files(info: &[u8]) -> Option<usize> {
    let info: Info = serde_json::from_slice(info).ok()?;
    Some(info.report.files.len()).filter(|count| *count > MANY_FILES)
}

/// What a session needs to use the shell on its disk with the name [`hotdesk_shell_disk::SERIAL`]. `deletion` is the
/// command that deletes the shell.
pub fn session_rules(deletion: &str) -> [Rule; 2] {
    [
        hotdesk_shell_disk::show(deletion),
        Rule::File(File::new(PROFILE, ENTER)),
    ]
}

/// The command that runs another one in the dev shell. Every login shell enters it.
pub fn inside(command: Vec<OsString>) -> Vec<OsString> {
    let shell = ["bash", "--login", "-c", "exec \"$@\"", "bash"].map(OsString::from);
    shell.into_iter().chain(command).collect()
}

/// Decides between a dev shell and the variables of the user in a session: those that the user has set by their
/// names stay as they are, and those that are off stay away, but the shell can replace what was only `matching`
/// a pattern. All of them are plain names.
pub fn priorities(exact: &[String], off: &[String], matching: &[String]) -> Option<Rule> {
    if exact.is_empty() && off.is_empty() && matching.is_empty() {
        return None;
    }
    let open: Vec<_> = OPEN
        .iter()
        .copied()
        .filter(|name| !exact.iter().any(|other| other == name))
        .chain(matching.iter().map(String::as_str))
        .collect();
    let content = format!(
        "hotdesk_open=\"{}\"\nhotdesk_off=\"{}\"\n",
        open.join(" "),
        off.join(" ")
    );
    Some(Rule::File(File::new(VARIABLES, content)))
}

impl Report {
    fn parts(&self) -> Parts<'_> {
        Parts {
            files: &self.files,
            links: &self.links,
            folders: &self.folders,
        }
    }
}

impl From<Report> for Shell {
    fn from(report: Report) -> Self {
        Self {
            name: report.shell,
            programs: report.programs,
        }
    }
}

fn system() -> String {
    // The VM has the same processor as the host.
    format!("{ARCH}-linux")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::os::unix::fs::symlink;
    use tempfile::TempDir;

    struct Fixture {
        _folder: TempDir,
        project: PathBuf,
    }

    /// Outside of Git, because these tests also run where there is none.
    fn fixture() -> Fixture {
        let folder = tempfile::tempdir().unwrap();
        let project = fs::canonicalize(folder.path()).unwrap().join("project");
        fs::create_dir_all(project.join("sub")).unwrap();
        for file in ["flake.nix", "toolchain", "sub/flake.nix", "source.c"] {
            fs::write(project.join(file), file).unwrap();
        }
        symlink("toolchain", project.join("link")).unwrap();
        Fixture {
            _folder: folder,
            project,
        }
    }

    impl Fixture {
        fn find(&self, choice: &str) -> Result<Found> {
            // Usually somewhere else
            let home = if choice.starts_with('~') {
                self.project.join("sub")
            } else {
                "/home".into()
            };
            let choice = if choice.is_empty() {
                Choice::Project
            } else {
                choice.parse::<Choice>().unwrap()
            };
            let choice = choice.with_folder(|folder| match folder.strip_prefix("~") {
                Ok(rest) => home.join(rest),
                Err(_) => self.project.join(folder),
            });
            // Like hotdesk, except for the links
            let check = |folder: &Path| {
                ensure!(!home.starts_with(folder), "contains the home folder");
                Ok(fs::canonicalize(folder).unwrap_or_else(|_| folder.to_owned()))
            };
            find(
                &choice,
                &self.project,
                &home,
                &Git::new("false".into()),
                &check,
            )
        }

        fn flake(&self, choice: &str) -> Flake {
            match self.find(choice).unwrap() {
                Found::Flake(flake) => *flake,
                other => panic!("{other:?}"),
            }
        }
    }

    /// A report of the VM about these files.
    fn result(file: &str) -> Vec<u8> {
        json!({
            "shell": "default",
            "programs": ["/nix/store/x/bin/tool"],
            "files": ["flake.nix", file],
            "links": ["link"],
            "folders": ["sub"],
        })
        .to_string()
        .into()
    }

    fn describe(flake: &Flake, copy: &Path) -> (Vec<u8>, Shell) {
        let described = flake
            .describe(copy, None, &result("toolchain"), &|| false)
            .unwrap();
        assert_eq!(described.origin, None);
        (described.info, described.shell)
    }

    fn fits(flake: &Flake, info: &[u8]) -> Option<Shell> {
        flake.fits(info, None, &|| false).unwrap()
    }

    fn copy(flake: &Flake, folder: &Path) {
        fs::create_dir(folder).unwrap();
        let copying = Copying {
            stopped: &|| false,
            large: &|_| {},
        };
        assert_eq!(flake.copy_to(folder, &copying).unwrap(), 0);
    }

    #[test]
    fn every_change_that_matters_is_noticed() {
        type Change = fn(&Path) -> std::io::Result<()>;
        let changes: &[(bool, Change)] = &[
            (true, |_| Ok(())),
            (true, |project| fs::write(project.join("source.c"), "new")),
            (true, |project| fs::write(project.join("new.c"), "new")),
            (false, |project| fs::write(project.join("flake.nix"), "new")),
            (false, |project| fs::write(project.join("toolchain"), "new")),
            (false, |project| fs::remove_file(project.join("toolchain"))),
            (false, |project| {
                fs::write(project.join("flake.lock"), "new")
            }),
            (false, |project| fs::write(project.join("sub/new"), "new")),
            (false, |project| {
                fs::remove_file(project.join("link"))?;
                symlink("source.c", project.join("link"))
            }),
        ];
        for (number, (is_same, change)) in changes.iter().enumerate() {
            let fixture = fixture();
            let flake = fixture.flake("");
            let (info, shell) = describe(&flake, &fixture.project);
            assert_eq!(shell.programs, ["/nix/store/x/bin/tool"]);
            change(&fixture.project).unwrap();
            let found = fits(&fixture.flake(""), &info);
            assert_eq!(found, is_same.then_some(shell), "{number}");
        }
    }

    #[test]
    fn a_change_during_the_preparation_is_noticed() {
        let fixture = fixture();
        let flake = fixture.flake("");
        let copied = fixture.project.parent().unwrap().join("copy");
        copy(&flake, &copied);
        let (info, _) = describe(&flake, &copied);
        assert!(fits(&flake, &info).is_some());
        fs::write(fixture.project.join("sub/new"), "").unwrap();
        let (info, _) = describe(&flake, &copied);
        assert_eq!(fits(&flake, &info), None);
    }

    #[test]
    fn a_shell_only_fits_what_it_was_made_for() {
        let fixture = fixture();
        let flake = fixture.flake("");
        let (info, shell) = describe(&flake, &fixture.project);
        assert_eq!(fits(&flake, &info), Some(shell));
        let mut other: serde_json::Value = serde_json::from_slice(&info).unwrap();
        other["system"] = "other-linux".into();
        assert_eq!(fits(&flake, other.to_string().as_bytes()), None);
        assert_eq!(fits(&fixture.flake("ci"), &info), None);
        let sub = fixture.project.join("sub").display().to_string();
        assert_eq!(fits(&fixture.flake(&sub), &info), None);
        assert_eq!(fits(&flake, b"{}"), None);
    }

    #[test]
    fn a_report_can_only_name_files_of_the_copy() {
        let fixture = fixture();
        let flake = fixture.flake("");
        let outside = fixture.project.parent().unwrap().join("key");
        fs::write(&outside, "secret").unwrap();
        for path in ["../key", outside.to_str().unwrap(), "missing", ""] {
            let result = flake.describe(&fixture.project, None, &result(path), &|| false);
            assert!(result.is_err(), "{path}");
        }
    }

    #[test]
    fn folders_that_no_vm_may_see_are_refused() {
        let fixture = fixture();
        for choice in ["~", "~/.."] {
            assert!(fixture.find(choice).is_err(), "{choice}");
        }
    }

    #[test]
    fn only_a_requested_flake_has_to_exist() {
        let fixture = fixture();
        fs::remove_file(fixture.project.join("flake.nix")).unwrap();
        assert!(matches!(fixture.find(""), Ok(Found::Nothing)));
        assert!(matches!(fixture.find("none"), Ok(Found::Nothing)));
        for (choice, reason) in [
            ("ci", "it has no flake.nix"),
            ("./missing", "it does not exist"),
            ("project/repo1", "write '.#project/repo1'"),
        ] {
            let error = fixture.find(choice).unwrap_err().to_string();
            assert!(error.ends_with(reason), "{choice}: {error}");
        }
    }

    #[test]
    fn a_project_that_became_a_part_of_another_one_is_refused() {
        let mut fixture = fixture();
        let outer = fixture.project.clone();
        fixture.project = outer.join("inner");
        fs::create_dir_all(fixture.project.join("shells")).unwrap();
        for folder in ["", "shells"] {
            fs::write(fixture.project.join(folder).join("flake.nix"), "").unwrap();
        }
        for choice in ["", "ci", "./shells"] {
            assert!(fixture.find(choice).is_ok(), "{choice}");
        }
        // As if the one of the project was deleted
        fs::create_dir_all(outer.join(".git/objects")).unwrap();
        for choice in ["", "ci", "./shells"] {
            let error = fixture.find(choice).unwrap_err().to_string();
            assert!(error.contains("is a part of"), "{choice}: {error}");
        }
    }

    #[test]
    fn a_flake_in_the_home_folder_does_not_include_the_rest() {
        let fixture = fixture();
        // Like a home folder in Git
        for path in [".git/objects", ".git/refs", "sub/shells"] {
            fs::create_dir_all(fixture.project.join(path)).unwrap();
        }
        fs::write(fixture.project.join(".git/HEAD"), "").unwrap();
        fs::write(fixture.project.join("sub/shells/flake.nix"), "").unwrap();
        let flake = fixture.flake("~/shells");
        let project = fixture.project.join("sub/shells");
        assert_eq!(flake.owner, Owner::Project(project));
        let copied = fixture.project.join("copy");
        copy(&flake, &copied);
        assert_eq!(fs::read_dir(copied).unwrap().count(), 1);
    }

    #[test]
    fn a_flake_on_a_server_stays_at_its_commit() {
        let fixture = fixture();
        let flake = fixture.flake("github:a/b?ref=v2#ci");
        assert_eq!(flake.owner, Owner::Address("github:a/b?ref=v2".to_owned()));
        assert_eq!(flake.place, "github:a/b?ref=v2#ci");
        let local = result;
        let result = |commit: &str| {
            let origin = json!({
                "resolved": format!("github:a/b/{commit}"),
                "commit": commit,
                "date": "2026-12-03T09:12:44Z",
            });
            let report = json!({
                "shell": "ci", "programs": [], "files": [], "links": [], "folders": [], "origin": origin,
            });
            report.to_string().into_bytes()
        };
        let describe = |origin: Option<&Origin>, result: &[u8]| {
            flake.describe(Path::new("/missing"), origin, result, &|| false)
        };
        let fits = |info: &[u8], origin: Option<&Origin>| {
            let shell = flake.fits(info, origin, &|| false).unwrap();
            shell.is_some()
        };
        let old = describe(None, &result("aa")).unwrap();
        let new = describe(None, &result("bb")).unwrap();
        for (one, other) in [(&old, &new), (&new, &old)] {
            assert!(fits(&one.info, one.origin.as_ref()));
            assert!(!fits(&one.info, other.origin.as_ref()));
            assert!(!fits(&one.info, None));
            assert!(flake.is_same_shell(&one.info));
            assert_eq!(flake.earlier(&one.info), None);
        }

        let address = |origin| flake.command(origin).pop().unwrap();
        assert_eq!(address(None), "github:a/b?ref=v2");
        assert_eq!(address(old.origin.as_ref()), "github:a/b/aa");
        let again = describe(old.origin.as_ref(), &result("aa")).unwrap();
        assert_eq!(again.origin, old.origin);
        assert!(describe(old.origin.as_ref(), &result("bb")).is_err());
        assert!(describe(None, &local("a")).is_err());

        // Nothing of the host gets into the VM.
        let rules = flake.rules("/copy".into());
        assert!(!rules.iter().any(|rule| matches!(rule, Rule::Mount(_))));
    }
}

/// Runs the script for login shells on this computer, with `bash`. It only sets variables and reads two files, which are
/// temporary here, and it uses no programs. Other tests run Git in temporary repositories.
#[cfg(test)]
mod integration {
    use super::*;
    use std::process::Command;

    fn git(folder: &Path, arguments: &[&str]) -> String {
        let output = Command::new("git")
            .args(["-c", "user.name=a", "-c", "user.email=a@localhost"])
            .args(arguments)
            .current_dir(folder)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_SYSTEM", "/dev/null")
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        String::from_utf8(output.stdout).unwrap().trim().to_owned()
    }

    fn commit(folder: &Path, file: &str, content: &str) -> String {
        fs::write(folder.join(file), content).unwrap();
        git(folder, &["add", "."]);
        git(folder, &["commit", "-q", "-m", "commit"]);
        git(folder, &["rev-parse", "HEAD"])
    }

    fn find_in(project: &Path, choice: &str) -> Result<Flake> {
        let choice = choice.parse::<Choice>().map_err(anyhow::Error::msg)?;
        let choice = choice.with_folder(|folder| project.join(folder));
        let git = Git::new("git".into());
        let check = |folder: &Path| Ok(folder.to_owned());
        match find(&choice, project, Path::new("/home"), &git, &check)? {
            Found::Flake(flake) => Ok(*flake),
            other => bail!("{other:?}"),
        }
    }

    /// Prepares the shell without a VM: Nix has read these files.
    fn prepare(flake: &Flake, files: &[&str]) -> Vec<u8> {
        let folder = tempfile::tempdir().unwrap();
        let copy = fs::canonicalize(folder.path()).unwrap();
        let copying = Copying {
            stopped: &|| false,
            large: &|_| {},
        };
        assert_eq!(flake.copy_to(&copy, &copying).unwrap(), 0);
        let result = serde_json::json!({
            "shell": "default", "programs": [], "files": files, "links": ["link"], "folders": ["sub"],
        });
        let result = result.to_string();
        let described = flake.describe(&copy, None, result.as_bytes(), &|| false);
        described.unwrap().info
    }

    #[test]
    fn versions_are_told_apart() {
        let folder = tempfile::tempdir().unwrap();
        let project = fs::canonicalize(folder.path()).unwrap();
        git(&project, &["init", "-q", "-b", "main"]);
        std::os::unix::fs::symlink("flake.nix", project.join("link")).unwrap();
        fs::create_dir(project.join("sub")).unwrap();
        fs::write(project.join("sub/flake.nix"), "").unwrap();
        let first = commit(&project, "flake.nix", "first");
        git(&project, &["tag", "v1"]);
        let fits = |choice: &str, info: &[u8]| {
            let flake = find_in(&project, choice).unwrap();
            flake.fits(info, None, &|| false).unwrap().is_some()
        };
        let prepared = |choice: &str| prepare(&find_in(&project, choice).unwrap(), &["flake.nix"]);
        let rev = format!("?rev={first}");
        let (own, main) = (prepared("."), prepared("?ref=main"));
        let (tag, fixed) = (prepared("?ref=v1"), prepared(&rev));

        // The same commit is the same source, however it was found.
        assert!(fits("?ref=main", &fixed) && fits(&rev, &main) && fits("?ref=v1", &main));
        // But the user's files are something else, also if they are equal now.
        assert!(!fits("?ref=main", &own) && !fits(".", &main) && !fits(".", &fixed));
        assert!(!fits("?ref=main&dir=sub", &main));

        fs::write(project.join("flake.nix"), "not committed").unwrap();
        assert!(fits("?ref=main", &main) && !fits(".", &own));
        git(&project, &["checkout", "-q", "."]);

        // The branch moves, but not the shell. A name of a commit only stands for this one.
        let second = commit(&project, "other", "");
        assert!(fits("?ref=main", &main) && fits("?ref=v1", &tag));
        assert!(!fits(&format!("?rev={second}"), &fixed));
        // Another name can have the same shell.
        assert!(fits("?ref=main", &tag) && fits("?ref=main", &fixed));
        assert!(!fits(&format!("?rev={second}"), &main));
        commit(&project, "sub/new", "");
        assert!(!fits("?ref=main", &main));
        let main = prepared("?ref=main");
        commit(&project, "flake.nix", "second");
        assert!(!fits("?ref=main", &main));
        assert!(fits("?ref=v1", &tag) && fits(&rev, &fixed));
        assert!(fits(&format!("?ref=main&rev={first}"), &fixed));

        // Not in these files any more
        git(&project, &["rm", "-q", "-r", "sub"]);
        assert!(fits("./sub?ref=v1", &prepared("?ref=v1&dir=sub")));
        for (choice, reason) in [
            ("?ref=missing", "no branch, tag"),
            ("?ref=v1&dir=missing", "has no missing/flake.nix"),
            ("?dir=missing", "it does not exist"),
        ] {
            let error = format!("{:#}", find_in(&project, choice).unwrap_err());
            assert!(error.contains(reason), "{choice}: {error}");
        }
    }

    #[test]
    fn an_earlier_version_can_do_without_the_current_one() {
        let folder = tempfile::tempdir().unwrap();
        let project = fs::canonicalize(folder.path()).unwrap();
        git(&project, &["init", "-q", "-b", "main"]);
        std::os::unix::fs::symlink("flake.nix", project.join("link")).unwrap();
        fs::create_dir(project.join("sub")).unwrap();
        let first = commit(&project, "flake.nix", "first");
        let rev = format!("?rev={first}");
        let choices = [".", "#ci", "?ref=main", &rev];
        let infos = choices.map(|choice| {
            let info = prepare(&find_in(&project, choice).unwrap(), &["flake.nix"]);
            (choice, info)
        });
        commit(&project, "flake.nix", "second");
        for (choice, info) in &infos {
            let flake = find_in(&project, choice).unwrap();
            for (other, info) in &infos {
                let earlier = flake.earlier(info);
                // The same one only, and what a commit has never changes.
                let is_possible = other == choice && *choice != rev;
                assert_eq!(earlier.is_some(), is_possible, "{choice} {other}");
            }
            if let Some((_, place)) = flake.earlier(info) {
                assert_eq!(Path::new(&place), project);
            }
        }
        // There was no shell, but there may be one now, and other systems cannot use it.
        let (_, info) = &infos[0];
        let flake = find_in(&project, ".").unwrap();
        for (key, value) in [("shell", None), ("system", Some("other"))] {
            let mut info: serde_json::Value = serde_json::from_slice(info).unwrap();
            info[key] = value.into();
            assert!(flake.earlier(info.to_string().as_bytes()).is_none());
        }
        assert!(flake.earlier(b"damaged").is_none());
    }

    #[test]
    fn a_commit_is_copied_as_it_is() {
        let folder = tempfile::tempdir().unwrap();
        let root = fs::canonicalize(folder.path()).unwrap();
        let project = root.join("project");
        fs::create_dir(&project).unwrap();
        git(&project, &["init", "-q", "-b", "main"]);
        std::os::unix::fs::symlink("/etc/passwd", project.join("link")).unwrap();
        let run = project.join("run");
        fs::write(&run, "run").unwrap();
        fs::set_permissions(&run, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
        let first = commit(&project, "flake.nix", "text");
        let module = format!("160000,{first},module");
        git(&project, &["update-index", "--add", "--cacheinfo", &module]);
        git(&project, &["commit", "-q", "-m", "module"]);
        let copy_of = |name: &str| {
            let copy = root.join(name);
            fs::create_dir(&copy).unwrap();
            let copying = Copying {
                stopped: &|| false,
                large: &|_| {},
            };
            find_in(&project, "?ref=main")
                .and_then(|flake| flake.copy_to(&copy, &copying))
                .map(|left_out| (copy, left_out))
        };
        let (copy, left_out) = copy_of("copy").unwrap();
        assert_eq!(left_out, 0);
        assert_eq!(fs::read(copy.join("flake.nix")).unwrap(), b"text");
        assert_eq!(
            fs::read_link(copy.join("link")).unwrap(),
            Path::new("/etc/passwd")
        );
        assert_eq!(fs::read_dir(copy.join("module")).unwrap().count(), 0);
        let is_executable = |name: &str| {
            let mode = std::os::unix::fs::PermissionsExt::mode(
                &fs::metadata(copy.join(name)).unwrap().permissions(),
            );
            mode & 0o111 != 0
        };
        assert!(is_executable("run") && !is_executable("flake.nix"));

        // An agent can write objects that Git itself would never create.
        let blob = git(&project, &["rev-parse", "main:flake.nix"]);
        let bytes = |hash: &str| -> Vec<u8> {
            let digits = (0..hash.len()).step_by(2);
            digits
                .map(|start| u8::from_str_radix(hash.get(start..start + 2).unwrap(), 16).unwrap())
                .collect()
        };
        let forge = |entries: &[(&str, &str)]| {
            let mut tree = Vec::new();
            for (name, hash) in entries {
                tree.extend(name.as_bytes());
                tree.push(0);
                tree.extend(bytes(hash));
            }
            let file = root.join("tree");
            fs::write(&file, tree).unwrap();
            let file = file.to_str().unwrap();
            let arguments = ["hash-object", "-t", "tree", "--literally", "-w", file];
            git(&project, &arguments)
        };
        let up = forge(&[("100644 outside", &blob)]);
        let target = root.join("link-target");
        fs::write(&target, "..").unwrap();
        let link = git(&project, &["hash-object", "-w", target.to_str().unwrap()]);
        for (name, entries, is_refused) in [
            (
                "parent",
                vec![("40000 ..", up.as_str()), ("100644 flake.nix", &blob)],
                false,
            ),
            (
                "slash",
                vec![
                    ("100644 ../outside", blob.as_str()),
                    ("100644 flake.nix", &blob),
                ],
                false,
            ),
            (
                "both",
                vec![
                    ("100644 flake.nix", blob.as_str()),
                    ("120000 x", &link),
                    ("40000 x", &up),
                ],
                true,
            ),
        ] {
            let tree = forge(&entries);
            let forged = git(&project, &["commit-tree", "-m", "forged", &tree]);
            git(&project, &["update-ref", "refs/heads/main", &forged]);
            assert_eq!(copy_of(name).is_err(), is_refused, "{name}");
            assert!(!root.join("outside").exists(), "{name}");
        }
    }

    /// Enters a stand-in for a shell with these variables, and returns some of them.
    fn enter(priorities: Option<Rule>, variables: &[(&str, &str)]) -> String {
        let folder = tempfile::tempdir().unwrap();
        let path = |name: &str| folder.path().join(name).display().to_string();
        if let Some(rule) = priorities {
            let Rule::File(file) = rule else {
                panic!("{rule:?}");
            };
            assert_eq!(file.target, Path::new(VARIABLES));
            fs::write(path("variables"), file.content).unwrap();
        }
        let shell = "for name in EDITOR LANG RUST_LOG RUST_SRC SET OFF OFF2 OTHER; do\n\
                     export $name=shell; done; IFS=:; export PATH=\"/shell:$PATH\"";
        fs::write(path("shell"), shell).unwrap();
        let script = ENTER
            .replace(VARIABLES, &path("variables"))
            .replace("/opt/hotdesk/dev-shell/environment", &path("shell"));
        // Notices if the script gets another path, which this test would have to replace as well.
        let lines = script.lines().filter(|line| !line.trim().starts_with('#'));
        for word in lines.flat_map(|line| line.split([' ', '"', '\'', '=', ';', '<', '>'])) {
            let is_ours = word == "/dev/null" || Path::new(word).starts_with(folder.path());
            assert!(is_ours || !word.starts_with('/'), "{word}");
        }
        fs::write(path("enter"), script).unwrap();
        let show = "set -eu; . \"$1\"; [[ $PATH == /shell:* ]]; [[ -z ${!hotdesk_*} ]]\n\
                    for name in EDITOR LANG RUST_LOG RUST_SRC SET OFF OTHER; do\n\
                    echo \"$name=${!name-}\"; done; [ -z \"${OFF2-}\" ] || echo OFF2";
        let output = Command::new("bash")
            .args(["--norc", "-c"])
            .arg(format!("PATH=/missing; {show}"))
            .args(["bash", &path("enter")])
            .current_dir(&folder)
            .env_clear()
            .env("HOME", folder.path())
            .env("PATH", std::env::var_os("PATH").unwrap())
            // Otherwise, Bash asks macOS for the language when LANG is unset, and crashes now and then.
            .env("LC_ALL", "C")
            .envs(variables.iter().copied())
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        assert!(output.stderr.is_empty(), "{output:?}");
        String::from_utf8(output.stdout).unwrap().replace('\n', " ")
    }

    #[test]
    fn the_user_wins_over_the_shell_and_the_shell_over_patterns() {
        let set = |names: &[&'static str]| -> Vec<_> {
            names.iter().map(|name| (*name, "set")).collect()
        };
        let names =
            |names: &[&str]| -> Vec<_> { names.iter().map(|name| (*name).to_owned()).collect() };
        assert_eq!(priorities(&[], &[], &[]), None);
        assert_eq!(
            enter(None, &set(&["EDITOR", "LANG", "SET"])),
            "EDITOR=shell LANG=shell RUST_LOG=shell RUST_SRC=shell SET=set OFF=shell OTHER=shell OFF2 "
        );
        let rule = priorities(
            &names(&["EDITOR", "SET"]),
            &names(&["OFF", "OFF2"]),
            &names(&["RUST_SRC"]),
        );
        assert_eq!(
            enter(rule, &set(&["EDITOR", "LANG", "RUST_SRC", "SET"])),
            "EDITOR=set LANG=shell RUST_LOG=shell RUST_SRC=shell SET=set OFF= OTHER=shell "
        );
        // Also if everything is up to the user
        let rule = priorities(&names(&["EDITOR", "LANG", "XDG_DATA_DIRS"]), &[], &[]);
        assert_eq!(
            enter(rule, &set(&["EDITOR", "LANG"])),
            "EDITOR=set LANG=set RUST_LOG=shell RUST_SRC=shell SET=shell OFF=shell OTHER=shell OFF2 "
        );
    }
}

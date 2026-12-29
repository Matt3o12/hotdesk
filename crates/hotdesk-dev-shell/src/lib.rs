//! Finds the dev shell of a project, and tells whether a prepared one still fits.
//!
//! The flake is not trusted. Nothing here evaluates it: that happens in a VM, with the scripts next to
//! this file. The host only compares files.
//!
//! A shell depends on all files that Nix has read for it, which the VM reports. Some things can change
//! a shell without reading a file. Of these, a new file for Nix, a new `flake.lock` and new names in
//! folders that Nix has listed are noticed too. What remains is a flake that asks whether a certain
//! other file exists.

mod choice;
mod folder;
mod source;

use std::{
    ffi::OsString,
    fs,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, bail, ensure};
use hotdesk_repository::{Git, Repository, project};
use hotdesk_rules::{Access, File, Mount, Rule};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

pub use crate::choice::Choice;
pub use crate::source::Copying;
use crate::source::{Parts, Source, hex};

const FLAKE: &str = "flake.nix";

/// Change this when the same scripts would give another result, or when `Info` changes.
const FORMAT: u32 = 1;

const PREPARE: &str = include_str!("prepare.sh");
const ENTER: &str = include_str!("enter.sh");

/// Tells the script which variables a shell can change.
const VARIABLES: &str = "/etc/hotdesk/variables";

/// Variables that a shell can always change, unless the user has set them.
const OPEN: &[&str] = &["XDG_DATA_DIRS", "LANG", "EDITOR"];

/// Folder for what the VM needs while it prepares a shell.
const INPUT: &str = "/run/hotdesk/shell";

/// Where the VM leaves what [`Flake::describe`] needs.
pub const RESULT: &str = "/run/hotdesk/shell/result.json";

/// Makes the disk usable for other VMs. It runs as root once everything else is done.
pub const FINISH: &str = include_str!("finish.sh");

/// If more files than this decide about a shell, it is probably built from the whole project.
const MANY_FILES: usize = 200;

/// A report with more than this makes no sense, and every start would have to compare it.
const MAX_PARTS: usize = 100_000;

#[derive(Debug)]
pub enum Found {
    Nothing,
    /// There is a flake, but Git does not know it, so Nix would not find it.
    Unknown(PathBuf),
    Flake(Flake),
}

/// A flake with a dev shell, or maybe without one.
#[derive(Debug)]
pub struct Flake {
    /// Only sessions of the same project can use what was prepared for it. This is the same folder for all
    /// worktrees of a repository. An agent in one of them can already change what happens in the others
    /// through the Git folder that they share.
    pub project: PathBuf,
    /// The folder with `flake.nix`
    pub folder: PathBuf,
    source: Source,
    /// The same folder in the source
    inside: String,
    /// What the user has asked for
    name: Option<String>,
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
}

/// Everything that is known about a prepared shell.
#[derive(Debug, Serialize, Deserialize)]
struct Info {
    /// The system and hotdesk's scripts
    system: String,
    inside: String,
    name: Option<String>,
    /// What all of this was like
    state: String,
    #[serde(flatten)]
    report: Report,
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
    let (folder, name) = match choice {
        Choice::None => return Ok(Found::Nothing),
        Choice::Project => (None, None),
        Choice::Named { folder, name, .. } => (folder.as_deref(), name.clone()),
    };
    let folder = match folder {
        Some(folder) => check(folder).context("cannot use the folder of the dev shell")?,
        None => current_project.to_owned(),
    };
    let flake = folder.join(FLAKE);
    if fs::symlink_metadata(&flake).is_err() {
        ensure!(
            *choice == Choice::Project,
            "there is no dev shell in {}, because {}{}",
            folder.display(),
            if folder.exists() {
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
    // This can be a folder above the one that the user has named.
    let checked = check(root).context("cannot use the repository of the dev shell")?;
    ensure!(
        checked == root,
        "{} is changing at the moment",
        root.display()
    );
    let repository = Repository::open(root)?;
    let files = match &repository {
        Some(_) => Some(git.files_in(root)?.values()?),
        None => None,
    };
    let project = repository
        .as_ref()
        .map_or(root, Repository::main_worktree)
        .to_owned();
    let source = Source::new(root.to_owned(), files)
        .with_context(|| format!("cannot use the files in {}", root.display()))?;
    let inside = folder.strip_prefix(root)?;
    if !source.has(&inside.join(FLAKE)) {
        if *choice != Choice::Project {
            bail!("{}", unknown(&flake));
        }
        return Ok(Found::Unknown(flake));
    }
    let inside = inside
        .to_str()
        .with_context(|| format!("Nix cannot use the path {}", folder.display()))?
        .to_owned();
    Ok(Found::Flake(Flake {
        project,
        folder,
        source,
        inside,
        name,
    }))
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
    /// The shell that was prepared earlier, if everything that decides about it is still the same.
    /// `system` stands for the system that it was prepared on. Fails soon after `stopped` returns true.
    pub fn fits(
        &self,
        info: &[u8],
        system: &str,
        stopped: &dyn Fn() -> bool,
    ) -> Result<Option<Shell>> {
        let Ok(info) = serde_json::from_slice::<Info>(info) else {
            return Ok(None);
        };
        let fits = info.system == made_with(system)
            && info.inside == self.inside
            && info.name == self.name
            && info.state == self.source.state(info.report.parts(), false, stopped)?;
        Ok(fits.then(|| info.report.into()))
    }

    /// Copies the flake to an empty folder without links on the way, from which a VM can prepare the
    /// shell. It gets nothing else of the host. Returns how many files are not in the copy, because
    /// another one has almost the same name.
    pub fn copy_to(&self, folder: &Path, copying: &Copying) -> Result<usize> {
        self.source
            .copy_to(folder, copying)
            .with_context(|| format!("cannot copy the flake in {}", self.folder.display()))
    }

    /// What the VM that prepares the shell receives. `copy` is a folder without links.
    pub fn rules(&self, copy: PathBuf) -> Vec<Rule> {
        let input = Path::new(INPUT);
        vec![
            Rule::Mount(Mount {
                source: copy,
                target: input.join("source"),
                access: Access::ReadOnly,
            }),
            Rule::File(File::new(input.join("prepare"), PREPARE)),
            Rule::File(File::new(input.join("enter"), ENTER)),
            Rule::Variable("LANG".to_owned(), "C.UTF-8".into()),
        ]
    }

    /// The command that prepares the shell.
    pub fn command(&self) -> Vec<OsString> {
        let script = Path::new(INPUT).join("prepare");
        let name = self.name.as_deref().unwrap_or_default();
        vec![
            "bash".into(),
            script.into(),
            self.inside.as_str().into(),
            name.into(),
        ]
    }

    /// Turns what the VM has left in [`RESULT`] into what has to be stored with the disk. The project
    /// may have changed in the meantime, so this depends on the copy that the VM has used.
    pub fn describe(
        &self,
        copy: &Path,
        result: &[u8],
        system: &str,
        stopped: &dyn Fn() -> bool,
    ) -> Result<(Vec<u8>, Shell)> {
        let report: Report =
            serde_json::from_slice(result).context("the VM has not described the dev shell")?;
        ensure!(
            report.files.len() + report.links.len() + report.folders.len() <= MAX_PARTS
                && report.programs.len() <= MAX_PARTS,
            "the dev shell depends on too many files"
        );
        let info = Info {
            system: made_with(system),
            inside: self.inside.clone(),
            name: self.name.clone(),
            state: self.source.at(copy).state(report.parts(), true, stopped)?,
            report,
        };
        Ok((serde_json::to_vec(&info)?, info.report.into()))
    }
}

/// How many files decide about a stored shell, if these are so many that it is prepared again after
/// almost every change.
pub fn many_files(info: &[u8]) -> Option<usize> {
    let info: Info = serde_json::from_slice(info).ok()?;
    Some(info.report.files.len()).filter(|count| *count > MANY_FILES)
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

fn made_with(system: &str) -> String {
    let mut hasher = Sha256::new();
    for part in [&FORMAT.to_string(), system, PREPARE, ENTER, FINISH] {
        hasher.update(part);
        hasher.update([0]);
    }
    hex(&hasher.finalize())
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
                Found::Flake(flake) => flake,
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
        flake
            .describe(copy, &result("toolchain"), "system", &|| false)
            .unwrap()
    }

    fn fits(flake: &Flake, info: &[u8], system: &str) -> Option<Shell> {
        flake.fits(info, system, &|| false).unwrap()
    }

    fn copy(flake: &Flake, folder: &Path) {
        fs::create_dir(folder).unwrap();
        let copying = Copying {
            stopped: &|| false,
            large: &|| {},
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
            let found = fits(&fixture.flake(""), &info, "system");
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
        assert!(fits(&flake, &info, "system").is_some());
        fs::write(fixture.project.join("sub/new"), "").unwrap();
        let (info, _) = describe(&flake, &copied);
        assert_eq!(fits(&flake, &info, "system"), None);
    }

    #[test]
    fn a_shell_only_fits_what_it_was_made_for() {
        let fixture = fixture();
        let flake = fixture.flake("");
        let (info, shell) = describe(&flake, &fixture.project);
        assert_eq!(fits(&flake, &info, "system"), Some(shell));
        assert_eq!(fits(&flake, &info, "other"), None);
        assert_eq!(fits(&fixture.flake("ci"), &info, "system"), None);
        let sub = fixture.project.join("sub").display().to_string();
        assert_eq!(fits(&fixture.flake(&sub), &info, "system"), None);
        assert_eq!(fits(&flake, b"{}", "system"), None);
    }

    #[test]
    fn a_report_can_only_name_files_of_the_copy() {
        let fixture = fixture();
        let flake = fixture.flake("");
        let outside = fixture.project.parent().unwrap().join("key");
        fs::write(&outside, "secret").unwrap();
        for path in ["../key", outside.to_str().unwrap(), "missing", ""] {
            let result = flake.describe(&fixture.project, &result(path), "system", &|| false);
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
    fn a_flake_in_the_home_folder_does_not_include_the_rest() {
        let fixture = fixture();
        // Like a home folder in Git
        for path in [".git/objects", ".git/refs", "sub/shells"] {
            fs::create_dir_all(fixture.project.join(path)).unwrap();
        }
        fs::write(fixture.project.join(".git/HEAD"), "").unwrap();
        fs::write(fixture.project.join("sub/shells/flake.nix"), "").unwrap();
        let flake = fixture.flake("~/shells");
        assert_eq!(flake.project, fixture.project.join("sub/shells"));
        let copied = fixture.project.join("copy");
        copy(&flake, &copied);
        assert_eq!(fs::read_dir(copied).unwrap().count(), 1);
    }
}

/// Runs the script for login shells on this computer, with `bash`. It only sets variables and reads two files, which are
/// temporary here, and it uses no programs.
#[cfg(test)]
mod integration {
    use super::*;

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
            .replace("/etc/hotdesk/dev-shell", &path("shell"));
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
        let output = std::process::Command::new("bash")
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

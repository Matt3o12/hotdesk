//! Rules that give Claude Code its state and settings in a VM.
//!
//! The folder with Claude's state is mounted, and Claude finds everything in it at the usual
//! places. What does not fit is replaced only in the VM, so no arguments for Claude are needed and
//! those of the user keep their meaning.
//!
//! An agent can write to the state, so nothing in it decides which files the next VM gets a copy
//! of. The only exception is the Nix store, see [`store`]. Nothing that the settings name is run on
//! the host.

mod account;
mod command;
mod links;
mod script;
mod settings;
mod store;
mod trust;
mod variables;

use std::{
    env,
    ffi::OsString,
    fmt::Write,
    fs::{self, DirBuilder, OpenOptions},
    io::{ErrorKind, Read},
    os::unix::fs::{DirBuilderExt, OpenOptionsExt},
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, ensure};
use hotdesk_rules::{Access, File, HOME, Link, Mount, Rule};
use rustix::fs::OFlags;
use serde_json::{Value, json};

use crate::store::Copies;
pub use crate::{
    account::{Account, Address, Api},
    command::Programs,
};

/// What users and packages call the program
pub const PROGRAM: &str = "claude";

const VARIABLE: &str = "CLAUDE_CONFIG_DIR";
const SETTINGS: &str = "settings.json";

/// Variables that nobody else can set. This one decides which folder is mounted, and comes from the host.
pub const RESERVED: &[&str] = &[VARIABLE];
/// Variables of Claude Code. This crate knows which of them make sense in a VM.
pub const DECIDED: &[&str] = &["ANTHROPIC_*", "CLAUDE*"];

/// A login that Claude has stored in the state, as it does in a VM.
const CREDENTIALS: &str = ".credentials.json";
/// A login in the environment.
const TOKEN: &str = "CLAUDE_CODE_OAUTH_TOKEN";

/// Has priority over everything that the user, the project or an argument says. Only settings from
/// the servers of an organization come before it.
const MANAGED_SETTINGS: &str = "/etc/claude-code/managed-settings.json";
const MANAGED_MEMORY: &str = "/etc/claude-code/CLAUDE.md";

/// What Claude should know about the VM. Has to change together with what the VM can do.
const SURROUNDINGS: &str = include_str!("surroundings.md");

/// Added to the surroundings, followed by a list of the folders.
const CACHES: &str = include_str!("caches.md");

/// Where an administrator of the host limits what Claude may do: on macOS, and on Linux.
const ORGANIZATION: [&str; 2] = ["Library/Application Support/ClaudeCode", "etc/claude-code"];
const ORGANIZATION_FILES: &[&str] = &[
    "CLAUDE.md",
    "managed-mcp.json",
    "managed-settings.d",
    "managed-settings.json",
];
/// macOS also has settings for all users, and in a folder with the name of a user for this one.
const PREFERENCES: &str = "Library/Managed Preferences";
const PREFERENCES_FILE: &str = "com.anthropic.claudecode.plist";

/// Only exists in hotdesk's VMs. If this is one, the files above are those of hotdesk.
const INSIDE: &str = "run/hotdesk";

/// Without a file, Claude complains if an earlier VM has left a backup of its own in the folder.
const EMPTY: &[u8] = b"{}";

/// More than anybody writes by hand.
const MAX_SETTINGS: u64 = 2 << 20;

/// Where Claude Code keeps its state on the host.
#[derive(Debug)]
pub struct State {
    pub folder: PathBuf,
    /// The user has set the variable. Then `.claude.json` is inside the folder instead of next to
    /// it.
    is_named: bool,
}

impl State {
    /// Finds the folder like Claude Code does, unless the user has named one for hotdesk. `uses_host` is whether the
    /// environment of the host counts. The folder does not have to exist.
    pub fn locate(home: &Path, named: Option<&Path>, uses_host: bool) -> Result<Self> {
        let named = match named {
            Some(folder) => Some(folder.into()),
            None if uses_host => env::var_os(VARIABLE).filter(|value| !value.is_empty()),
            None => None,
        };
        Ok(Self {
            is_named: named.is_some(),
            folder: match named {
                Some(folder) => std::path::absolute(folder)
                    .with_context(|| format!("{VARIABLE} is not a usable path"))?,
                None => home.join(".claude"),
            },
        })
    }
}

/// A folder in the VM that is kept for later VMs, but that the host does not see.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cache {
    pub path: PathBuf,
    /// Whether other projects can use it, too
    pub is_shared: bool,
}

/// What the rules depend on. All paths are those of the host and without links.
#[derive(Debug)]
pub struct Host<'a> {
    pub home: &'a Path,
    pub project: &'a Path,
    /// The folder with Claude's state.
    pub state: &'a Path,
    /// Folders that have the same path in the VM, including the state.
    pub visible: &'a [PathBuf],
    pub caches: &'a [Cache],
    pub programs: &'a Programs,
}

/// Whether the user trusts the project.
#[derive(Debug)]
pub struct Trust<'a> {
    /// The main worktree of the project's repository, for which Claude stores the answer. Outside of Git,
    /// the project.
    pub repository: &'a Path,
    /// The user has said so in an earlier VM.
    pub is_known: bool,
}

#[derive(Debug, Default)]
pub struct Section {
    pub rules: Vec<Rule>,
    /// What does not work as the user may expect.
    pub warnings: Vec<String>,
    /// The same, but only certain if all programs of the VM are known.
    pub uncertain_warnings: Vec<String>,
    /// A script for the VM after Claude has ended. It prints `true` if the user trusts the project now.
    /// Missing if this is known, if Claude keeps the answer itself, or if its state is damaged.
    pub trust_question: Option<OsString>,
    /// The user has taken care of the login at a cloud provider.
    has_cloud_login: bool,
    /// Files that can contain a login, each with its key for that. Only [`Section::account`] looks into them.
    logins: Vec<(PathBuf, &'static str)>,
    /// Those of the user, as Claude finds them in the VM
    settings: Option<Value>,
    /// The user has settings, but hotdesk has not read them.
    has_unknown_settings: bool,
}

/// Creates an empty folder for the state, as Claude Code itself would do. Returns whether it was
/// missing.
pub fn create(folder: &Path) -> Result<bool> {
    if folder.exists() {
        return Ok(false);
    }
    DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(folder)
        .with_context(|| format!("cannot create {}", folder.display()))?;
    Ok(true)
}

/// Whether a variable only means something to Claude, and may contain a login.
pub fn decides(name: &str) -> bool {
    DECIDED
        .iter()
        .any(|pattern| name.starts_with(pattern.trim_end_matches('*')))
}

/// Whether a pattern with a `*` at the end matches variables that only mean something to Claude.
pub fn overlaps(pattern: &str) -> bool {
    let start = pattern.trim_end_matches('*');
    let mut decided = DECIDED.iter().map(|pattern| pattern.trim_end_matches('*'));
    decided.any(|other| start.starts_with(other) || other.starts_with(start))
}

/// For a VM that gets no login, no state and no variables of Claude. The user can still log in there by hand, so
/// Claude knows where it is.
pub fn without_account(caches: &[Cache]) -> Section {
    Section {
        rules: managed(caches),
        ..Section::default()
    }
}

/// What Claude has to know about every VM. Nothing in it comes from the user.
fn managed(caches: &[Cache]) -> Vec<Rule> {
    let settings = json!({ "sandbox": { "enabled": false } });
    vec![
        Rule::File(File::new(MANAGED_SETTINGS, settings.to_string())),
        Rule::File(File::new(MANAGED_MEMORY, surroundings(caches))),
    ]
}

/// The places in the VM that Claude always needs, wherever its state is on the host. `is_usual` is whether the state is
/// certain to be at the usual place there.
pub fn places(is_usual: bool) -> Vec<Rule> {
    let home = Path::new(HOME);
    let folder = home.join(".claude");
    let mut rules = vec![Rule::Link(Link {
        destination: folder.clone(),
        path: folder,
    })];
    if is_usual {
        rules.push(Rule::File(File::new(home.join(".claude.json"), EMPTY)));
    }
    rules
}

/// `named` are the variables that the user passes on or sets on purpose. They reach the VM anyway.
///
/// Nothing on the host is changed. The state folder has to exist before the VM starts, see [`create`].
pub fn rules(
    state: &State,
    host: &Host,
    trust: &Trust,
    environment: impl Iterator<Item = (OsString, OsString)>,
    named: &[String],
) -> Result<Section> {
    let mut section = Section {
        has_cloud_login: named.iter().any(|name| variables::is_cloud_login(name)),
        logins: vec![
            (host.state.join(CREDENTIALS), "claudeAiOauth"),
            (
                if state.is_named {
                    host.state
                } else {
                    host.home
                }
                .join(".claude.json"),
                "primaryApiKey",
            ),
        ],
        ..Section::default()
    };
    section.rules.extend(managed(host.caches));
    // Nobody can scroll in a pager for Claude.
    for name in ["PAGER", "GIT_PAGER"] {
        section
            .rules
            .push(Rule::Variable(name.to_owned(), "cat".into()));
    }
    let environment: Vec<_> = environment.collect();
    for (name, value) in &environment {
        let name = name.to_string_lossy();
        if name == variables::SHELL_PREFIX && !value.is_empty() && !named.iter().any(|n| *n == name)
        {
            section.warnings.push(format!(
                "{name} is not passed on, because the VM may not have the program"
            ));
        } else if variables::is_cloud(&name, value) {
            section.warn_about_cloud(&name);
        } else if variables::is_local_api(&name, &value.to_string_lossy()) {
            section.warn_about_local_api(&name);
        }
    }
    section.rules.extend(
        variables::forwarded(environment.iter().cloned())
            .map(|(name, value)| Rule::Variable(name, value)),
    );
    if has_organization(Path::new("/"), host.home) {
        section.warnings.push(
            "the settings of your organization for Claude Code do not apply in the VM".to_owned(),
        );
    }

    if !state.is_named {
        // The VM only gets a copy, because a single file cannot be shared.
        let path = host.home.join(".claude.json");
        let content = match read(&path, u64::MAX)? {
            Content::File(content) => content,
            Content::Missing | Content::TooLarge => EMPTY.to_owned(),
            Content::Link => {
                section.warnings.push(format!(
                    "Claude does not get {}, because it is a link",
                    path.display()
                ));
                EMPTY.to_owned()
            }
        };
        let has_login = host.state.join(CREDENTIALS).exists()
            || environment.iter().any(|(name, _)| name == TOKEN);
        let target = Path::new(HOME).join(".claude.json");
        let content = section.adjust_state(content, host.project, trust, &target, has_login);
        section.rules.push(Rule::File(File::new(target, content)));
    }

    match fs::metadata(host.state) {
        Ok(metadata) => ensure!(
            metadata.is_dir(),
            "{} is not a folder, but should contain Claude's state",
            host.state.display()
        ),
        // It will be created, and is empty then.
        Err(error) if error.kind() == ErrorKind::NotFound => {}
        Err(error) => {
            return Err(error).with_context(|| format!("cannot use {}", host.state.display()));
        }
    }
    let usual = Path::new(HOME).join(".claude");
    // Claude stores paths of files in the folder, for example those of plugins. Use the ones that
    // are right on both sides.
    let target = if state.is_named {
        section.set(VARIABLE, host.state);
        section.link(&usual, host.state);
        host.state.to_owned()
    } else {
        section.set("CLAUDE_CODE_PLUGIN_CACHE_DIR", &host.state.join("plugins"));
        section.link(host.state, &usual);
        usual
    };
    // For commands with "~" or "$HOME"
    if let Ok(path) = host.state.strip_prefix(host.home) {
        section.link(&Path::new(HOME).join(path), &target);
    }
    section.rules.push(Rule::Mount(Mount {
        source: host.state.to_owned(),
        target: target.clone(),
        access: Access::Writable,
    }));

    let mut copies = Copies::new(host.programs);
    section.add_settings(host, &target, &mut copies)?;
    let broken = links::copy(host, &mut copies);
    section.warn_about_links(&broken);
    section.rules.extend(copies.into_files().map(Rule::File));
    Ok(section)
}

fn surroundings(caches: &[Cache]) -> String {
    let mut text = SURROUNDINGS.to_owned();
    if !caches.is_empty() {
        text.push_str(CACHES);
        for cache in caches {
            let remark = if cache.is_shared {
                ". Other projects of the user share it and see what is in it"
            } else {
                ""
            };
            let _ = writeln!(text, "  - `{}`{remark}", cache.path.display());
        }
    }
    text
}

fn has_organization(system: &Path, home: &Path) -> bool {
    if system.join(INSIDE).exists() {
        return false;
    }
    let preferences = system.join(PREFERENCES);
    let own = home.file_name().map(|user| preferences.join(user));
    let preferences = own.into_iter().chain([preferences]);
    ORGANIZATION
        .iter()
        .flat_map(|folder| {
            ORGANIZATION_FILES
                .iter()
                .map(move |file| system.join(folder).join(file))
        })
        .chain(preferences.map(|folder| folder.join(PREFERENCES_FILE)))
        .any(|path| path.exists())
}

impl Section {
    /// Enters answers that the user has given before, because what a VM writes to its copy is lost.
    fn adjust_state(
        &mut self,
        content: Vec<u8>,
        project: &Path,
        trust: &Trust,
        target: &Path,
        has_login: bool,
    ) -> Vec<u8> {
        let Ok(Value::Object(mut state)) = serde_json::from_slice(&content) else {
            // Claude deals with it.
            return content;
        };
        if has_login {
            // Claude's first questions include the login. Without this, somebody who only uses Claude
            // in VMs would have to log in again each time.
            state.insert("hasCompletedOnboarding".to_owned(), true.into());
        }
        let folders = [project, trust.repository];
        if trust.is_known {
            trust::answer(&mut state, project);
        } else if !trust::is_answered(&state, folders) {
            self.trust_question = Some(trust::question(target, folders));
        }
        if has_login || trust.is_known {
            Value::from(state).to_string().into()
        } else {
            content
        }
    }

    fn set(&mut self, name: &str, value: &Path) {
        self.rules
            .push(Rule::Variable(name.to_owned(), value.into()));
    }

    fn link(&mut self, path: &Path, destination: &Path) {
        if path != destination {
            self.rules.push(Rule::Link(Link {
                path: path.to_owned(),
                destination: destination.to_owned(),
            }));
        }
    }

    /// Replaces the user's settings with adjusted ones, if there is something to adjust.
    fn add_settings(&mut self, host: &Host, target: &Path, copies: &mut Copies) -> Result<()> {
        let path = host.state.join(SETTINGS);
        let (content, stored) = match read(&path, MAX_SETTINGS)? {
            Content::Missing => return Ok(()),
            Content::File(content) => (content, None),
            Content::TooLarge => {
                self.has_unknown_settings = true;
                self.warnings.push(format!(
                    "your settings in {} are too large, so {NOT_ADAPTED}",
                    path.display()
                ));
                return Ok(());
            }
            Content::Link => {
                let destination = fs::read_link(&path).unwrap_or_default();
                match copies.read(&destination) {
                    Some(content) if copies.contains(&destination) => (content, Some(destination)),
                    // Broken on the host as well
                    _ if !path.exists() => return Ok(()),
                    _ => {
                        self.has_unknown_settings = true;
                        self.warnings.push(linked_settings(host, &path));
                        return Ok(());
                    }
                }
            }
        };
        let adjusted = settings::adjust(&content, host, copies);
        let is_changed = adjusted.as_ref().is_some_and(|(value, _)| {
            serde_json::from_slice(&content).ok().as_ref() != Some(value)
        });
        let content = match &adjusted {
            Some((value, _)) if is_changed => serde_json::to_vec_pretty(value)?,
            _ => content,
        };
        if let Some((value, changes)) = adjusted {
            self.warn_about_settings(&changes);
            self.settings = Some(value);
        }
        match stored {
            Some(path) => copies.insert(&path, content),
            None if is_changed => {
                let file = File::new(target.join(SETTINGS), content);
                self.rules.push(Rule::Cover(file));
            }
            None => {}
        }
        Ok(())
    }

    fn warn_about_settings(&mut self, changes: &settings::Changes) {
        for name in &changes.cloud {
            self.warn_about_cloud(name);
        }
        for name in &changes.local_api {
            self.warn_about_local_api(name);
        }
        if !changes.left_out.is_empty() {
            self.uncertain_warnings.push(format!(
                "some of your settings for Claude do not work in the VM and are left out: {}",
                changes.left_out.join(", ")
            ));
        }
        if !changes.blocking.is_empty() {
            self.uncertain_warnings.push(format!(
                "the VM lacks a program for a hook that must not fail, so Claude will be blocked: {}",
                changes.blocking.join(", ")
            ));
        }
        if !changes.unchecked.is_empty() {
            self.uncertain_warnings.push(format!(
                "cannot tell whether all of your hooks work in the VM. Not checked: {}",
                changes.unchecked.join(", ")
            ));
        }
        if changes.has_sandbox {
            self.warnings.push(
                "Claude's command sandbox is off in the VM, so your limits for files and hosts do \
                 not hold for every command that Claude runs"
                    .to_owned(),
            );
        }
    }

    fn warn_about_cloud(&mut self, name: &str) {
        if self.has_cloud_login {
            return;
        }
        let warning = format!(
            "{name} is set, but the credentials of cloud providers are not passed on. Claude may not \
             be able to log in"
        );
        self.warn_once(warning);
    }

    fn warn_about_local_api(&mut self, name: &str) {
        self.warn_once(format!(
            "{name} names this computer itself, but in the VM it means the VM. Claude can only reach a \
             server on this computer through another address of it"
        ));
    }

    /// The same can be in the environment and in the settings.
    fn warn_once(&mut self, warning: String) {
        if !self.warnings.contains(&warning) {
            self.warnings.push(warning);
        }
    }

    fn warn_about_links(&mut self, broken: &[PathBuf]) {
        const SHOWN: usize = 3;
        if broken.is_empty() {
            return;
        }
        let mut names: Vec<_> = broken
            .iter()
            .take(SHOWN)
            .map(|path| path.display().to_string())
            .collect();
        if broken.len() > SHOWN {
            names.push(format!("and {} more", broken.len() - SHOWN));
        }
        self.warnings.push(format!(
            "Claude cannot use these links in its folder, because they lead to something that the VM \
             does not get: {}",
            names.join(", ")
        ));
    }
}

const NOT_ADAPTED: &str =
    "hotdesk cannot adapt them to the VM. Hooks may fail, and rules for files in ~/ do not apply";

/// Rules for permissions could be among the settings, so the user has to know.
fn linked_settings(host: &Host, path: &Path) -> String {
    let effect = if host.sees(path) {
        NOT_ADAPTED
    } else {
        "Claude runs without them, and without the limits in them"
    };
    format!(
        "your settings in {} are a link to another folder, so {effect}. A file, or a link into the \
         Nix store, works",
        path.display()
    )
}

enum Content {
    Missing,
    File(Vec<u8>),
    Link,
    TooLarge,
}

/// Reads a file, but does not follow a link. An agent could have created it.
fn read(path: &Path, limit: u64) -> Result<Content> {
    // Without waiting for the other side of a named pipe
    let flags = OFlags::NOFOLLOW | OFlags::NONBLOCK;
    let opened = OpenOptions::new()
        .read(true)
        .custom_flags(flags.bits().cast_signed())
        .open(path);
    let file = match opened {
        Ok(file) => file,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(Content::Missing),
        Err(_) if path.is_symlink() => return Ok(Content::Link),
        Err(error) => return Err(error).with_context(|| format!("cannot read {}", path.display())),
    };
    let metadata = file.metadata()?;
    if !metadata.is_file() {
        // Claude cannot read it either.
        return Ok(Content::Missing);
    }
    if metadata.len() > limit {
        return Ok(Content::TooLarge);
    }
    let mut content = Vec::new();
    file.take(limit)
        .read_to_end(&mut content)
        .with_context(|| format!("cannot read {}", path.display()))?;
    Ok(Content::File(content))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;
    use tempfile::TempDir;

    /// A home folder with a project, a secret, and a state folder.
    struct Fixture {
        _folder: TempDir,
        home: PathBuf,
        is_trusted: bool,
    }

    impl Fixture {
        fn new() -> Self {
            let folder = tempfile::tempdir().unwrap();
            let home = fs::canonicalize(folder.path()).unwrap();
            for path in [".claude/skills", "project", "secrets"] {
                fs::create_dir_all(home.join(path)).unwrap();
            }
            fs::write(home.join("secrets/key"), "top-secret").unwrap();
            Self {
                _folder: folder,
                home,
                is_trusted: false,
            }
        }

        fn write(&self, path: &str, content: &str) {
            fs::write(self.home.join(path), content).unwrap();
        }

        fn section(&self, is_named: bool) -> Section {
            self.section_with(is_named, &[])
        }

        fn section_with(&self, is_named: bool, environment: &[(&str, &str)]) -> Section {
            self.section_naming(is_named, environment, &[])
        }

        fn section_naming(
            &self,
            is_named: bool,
            environment: &[(&str, &str)],
            named: &[String],
        ) -> Section {
            let folder = self.home.join(".claude");
            let project = self.home.join("project");
            let programs = Programs::new("/usr/bin/bash\n/usr/bin/cat\n/usr/bin/sh\n");
            let host = Host {
                home: &self.home,
                project: &project,
                state: &folder,
                visible: &[project.clone(), folder.clone()],
                caches: &[],
                programs: &programs,
            };
            let state = State {
                folder: folder.clone(),
                is_named,
            };
            let environment = environment.iter();
            let environment = environment.map(|(name, value)| (name.into(), value.into()));
            let trust = Trust {
                repository: &project,
                is_known: self.is_trusted,
            };
            rules(&state, &host, &trust, environment, named).unwrap()
        }
    }

    impl Section {
        fn content(&self, target: &Path) -> Option<&[u8]> {
            self.rules.iter().find_map(|rule| match rule {
                Rule::File(file) | Rule::Cover(file) if file.target == target => {
                    Some(file.content.as_slice())
                }
                _ => None,
            })
        }

        fn mount(&self) -> Option<&Mount> {
            self.rules.iter().find_map(|rule| match rule {
                Rule::Mount(mount) => Some(mount),
                _ => None,
            })
        }

        fn has_warning(&self, text: &str) -> bool {
            let warnings = self.warnings.iter().chain(&self.uncertain_warnings);
            warnings.into_iter().any(|warning| warning.contains(text))
        }
    }

    #[test]
    fn the_place_of_the_state_depends_on_the_variable() {
        let fixture = Fixture::new();
        fixture.write(".claude.json", "{\"a\": 1}");
        fixture.write(".claude/settings.json", "{\"apiKeyHelper\": \"missing\"}");
        let source = fixture.home.join(".claude");
        let usual = Path::new("/home/agent/.claude");
        let copy = Path::new("/home/agent/.claude.json");

        let section = fixture.section(false);
        assert_eq!(section.mount().unwrap().target, usual);
        assert_eq!(section.content(copy).unwrap(), b"{\"a\": 1}");
        assert_eq!(section.content(&usual.join(SETTINGS)).unwrap(), b"{}");
        assert!(section.has_warning("left out: apiKeyHelper"));

        let section = fixture.section(true);
        assert_eq!(section.mount().unwrap().target, source);
        assert_eq!(section.content(copy), None);
        assert_eq!(section.content(&source.join(SETTINGS)).unwrap(), b"{}");
        let variable = Rule::Variable(VARIABLE.to_owned(), source.into());
        assert!(section.rules.contains(&variable));
    }

    #[test]
    fn claude_learns_which_folders_are_caches() {
        assert_eq!(surroundings(&[]), SURROUNDINGS);
        let cache = |path: &str, is_shared| Cache {
            path: path.into(),
            is_shared,
        };
        let text = surroundings(&[
            cache("/work/target", false),
            cache("/home/agent/.a b", true),
        ]);
        assert!(text.starts_with(SURROUNDINGS));
        assert!(text.ends_with(
            "again.\n  - `/work/target`\n  - `/home/agent/.a b`. Other projects of the user share it and see what is in it\n"
        ));
    }

    #[test]
    fn links_do_not_lead_to_other_files() {
        let fixture = Fixture::new();
        let state = fixture.home.join(".claude");
        let secret = fixture.home.join("secrets/key");
        for link in [
            state.join("CLAUDE.md"),
            state.join("skills/a"),
            state.join(SETTINGS),
            fixture.home.join(".claude.json"),
        ] {
            symlink(&secret, link).unwrap();
        }
        // By way of the store
        let detour = Path::new("/nix/store/../..").join(secret.strip_prefix("/").unwrap());
        symlink(detour, state.join("skills/b")).unwrap();
        symlink("/nix/store", state.join("skills/all")).unwrap();

        let section = fixture.section(false);
        for rule in &section.rules {
            if let Rule::File(file) | Rule::Cover(file) = rule {
                assert!(!file.content.starts_with(b"top-secret"), "{file:?}");
                assert!(!file.target.starts_with("/nix"), "{file:?}");
            }
        }
        assert!(section.has_warning("CLAUDE.md, skills/a, skills/all, and 1 more"));
        assert!(section.has_warning("Claude runs without them"));
        assert!(section.has_warning("because it is a link"));
    }

    #[test]
    fn settings_cannot_name_other_files() {
        let fixture = Fixture::new();
        let settings = json!({
            "statusLine": { "type": "command", "command": "~/secrets/key" },
            "apiKeyHelper": format!("cat {}/secrets/key", fixture.home.display()),
        });
        fixture.write(".claude/settings.json", &settings.to_string());
        let section = fixture.section(false);
        assert!(section.has_warning("left out: apiKeyHelper, statusLine"));
        assert!(!section.rules.iter().any(|rule| matches!(
            rule,
            Rule::File(file) if file.content.starts_with(b"top-secret")
        )));
    }

    #[test]
    fn settings_that_are_too_large_are_noticed() {
        let fixture = Fixture::new();
        let size = usize::try_from(MAX_SETTINGS).unwrap();
        fixture.write(".claude/settings.json", &" ".repeat(size + 1));
        assert!(fixture.section(false).has_warning("are too large"));
    }

    #[test]
    fn limits_of_an_organization_are_noticed() {
        let home = Path::new("/Users/me");
        let system = tempfile::tempdir().unwrap();
        let system = system.path();
        let write = |path: &str| {
            let path = system.join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, "").unwrap();
        };
        let preferences = "Library/Managed Preferences";
        write(&format!("{preferences}/other/{PREFERENCES_FILE}"));
        assert!(!has_organization(system, home));
        write(&format!("{preferences}/me/{PREFERENCES_FILE}"));
        assert!(has_organization(system, home));
        assert!(!has_organization(system, Path::new("/Users/you")));
        for file in [
            "Library/Application Support/ClaudeCode/managed-mcp.json",
            "etc/claude-code/managed-settings.json",
        ] {
            write(file);
            assert!(has_organization(system, Path::new("/Users/you")), "{file}");
            fs::remove_file(system.join(file)).unwrap();
        }
        // In a VM, hotdesk itself has written them.
        write("etc/claude-code/managed-settings.json");
        fs::create_dir_all(system.join(INSIDE)).unwrap();
        assert!(!has_organization(system, home));
    }

    #[test]
    fn missing_variables_are_noticed() {
        let fixture = Fixture::new();
        fixture.write(
            ".claude/settings.json",
            r#"{"env": {"CLAUDE_CODE_USE_BEDROCK": "1"}}"#,
        );
        let section = fixture.section_with(
            false,
            &[
                ("AWS_SECRET_ACCESS_KEY", "top-secret"),
                ("CLAUDE_CODE_USE_BEDROCK", "1"),
                ("CLAUDE_CODE_SHELL_PREFIX", "top-secret"),
            ],
        );
        assert_eq!(section.warnings.len(), 2, "{:?}", section.warnings);
        assert!(section.has_warning("CLAUDE_CODE_USE_BEDROCK is set"));
        assert!(section.has_warning("CLAUDE_CODE_SHELL_PREFIX is not passed on"));
        assert!(!format!("{section:?}").contains("top-secret"));
    }

    #[test]
    fn variables_that_the_user_has_named_are_not_missing() {
        let fixture = Fixture::new();
        fixture.write(
            ".claude/settings.json",
            r#"{"env": {"CLAUDE_CODE_USE_BEDROCK": "1"}}"#,
        );
        let environment = [
            ("CLAUDE_CODE_USE_BEDROCK", "1"),
            ("CLAUDE_CODE_SHELL_PREFIX", "wrapper"),
        ];
        for login in ["AWS_PROFILE", "CLAUDE_CODE_USE_BEDROCK"] {
            let named = [login, "CLAUDE_CODE_SHELL_PREFIX"].map(ToOwned::to_owned);
            let section = fixture.section_naming(false, &environment, &named);
            assert_eq!(section.warnings, [] as [String; 0]);
        }
    }

    #[test]
    fn a_missing_folder_is_only_created_on_request() {
        let fixture = Fixture::new();
        let state = fixture.home.join(".claude");
        fs::remove_dir_all(&state).unwrap();
        // The rules are already those for the new folder.
        let rules = fixture.section(false).rules;
        assert!(!state.exists());
        assert!(create(&state).unwrap());
        assert!(!create(&state).unwrap());
        assert!(fixture.section(false).mount().is_some());
        assert_eq!(fixture.section(false).rules, rules);
    }

    #[test]
    fn who_has_a_login_is_not_asked_for_it_again() {
        let fixture = Fixture::new();
        let state = |fixture: &Fixture, environment| {
            let section = fixture.section_with(false, environment);
            let content = section.content(Path::new("/home/agent/.claude.json"));
            String::from_utf8(content.unwrap().to_vec()).unwrap()
        };
        assert_eq!(state(&fixture, &[]), "{}");
        let answered = r#"{"hasCompletedOnboarding":true}"#;
        assert_eq!(state(&fixture, &[(TOKEN, "x")]), answered);

        fixture.write(".claude/.credentials.json", "{}");
        assert_eq!(state(&fixture, &[]), answered);
        fixture.write(".claude.json", r#"{"theme":"light"}"#);
        let both = r#"{"hasCompletedOnboarding":true,"theme":"light"}"#;
        assert_eq!(state(&fixture, &[]), both);
        fixture.write(".claude.json", "no JSON");
        assert_eq!(state(&fixture, &[]), "no JSON");
    }

    #[test]
    fn the_account_is_that_of_the_state() {
        let fixture = Fixture::new();
        let has_login = |is_named| {
            let account = fixture.section(is_named).account(&[]);
            account.unwrap().has_login
        };
        let login = r#"{"primaryApiKey": "top-secret"}"#;
        assert!(!has_login(false) && !has_login(true));
        fixture.write(".claude.json", login);
        assert!(has_login(false) && !has_login(true));
        fixture.write(".claude.json", "{}");
        fixture.write(".claude/.claude.json", login);
        assert!(!has_login(false) && has_login(true));
        fixture.write(
            ".claude/.credentials.json",
            r#"{"claudeAiOauth": {"a": 1}}"#,
        );
        assert!(has_login(false));
    }

    #[test]
    fn nothing_is_said_about_the_account_without_the_settings() {
        let fixture = Fixture::new();
        let settings = fixture.home.join(".claude/settings.json");
        fixture.write(
            ".claude/.credentials.json",
            r#"{"claudeAiOauth": {"a": 1}}"#,
        );
        fixture.write("project/settings.json", "{}");
        symlink(fixture.home.join("project/settings.json"), &settings).unwrap();
        assert_eq!(fixture.section(false).account(&[]), None);
        fs::remove_file(&settings).unwrap();
        let large = " ".repeat(usize::try_from(MAX_SETTINGS).unwrap() + 1);
        fixture.write(".claude/settings.json", &large);
        assert_eq!(fixture.section(false).account(&[]), None);
        // Claude has none either.
        fs::remove_file(&settings).unwrap();
        symlink("missing", &settings).unwrap();
        assert!(fixture.section(false).account(&[]).is_some());
    }

    #[test]
    fn trust_is_only_asked_for_once() {
        let mut fixture = Fixture::new();
        let target = Path::new("/home/agent/.claude.json");
        assert!(fixture.section(false).trust_question.is_some());
        // Then Claude keeps the answer itself.
        assert_eq!(fixture.section(true).trust_question, None);

        fixture.is_trusted = true;
        let section = fixture.section(false);
        assert_eq!(section.trust_question, None);
        let project = fixture.home.join("project");
        let answered = json!({ "projects": { project.to_str().unwrap(): { "hasTrustDialogAccepted": true } } });
        let content = section.content(target).unwrap();
        assert_eq!(content, answered.to_string().as_bytes());
        // The host is not told.
        assert!(!fixture.home.join(".claude.json").exists());

        fixture.is_trusted = false;
        fixture.write(".claude.json", &answered.to_string());
        assert_eq!(fixture.section(false).trust_question, None);
    }

    #[test]
    fn an_api_on_the_host_itself_is_mentioned_once() {
        let fixture = Fixture::new();
        let url = "http://localhost:4000";
        let settings = json!({ "env": { "ANTHROPIC_BASE_URL": url } });
        fixture.write(".claude/settings.json", &settings.to_string());
        let section = fixture.section_with(false, &[("ANTHROPIC_BASE_URL", url)]);
        let [warning] = section.warnings.as_slice() else {
            panic!("{:?}", section.warnings);
        };
        assert!(warning.starts_with("ANTHROPIC_BASE_URL names this computer"));
    }
}

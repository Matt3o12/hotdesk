//! Rules that give Claude Code its state and settings in a VM.
//!
//! The folder with Claude's state is mounted, and Claude finds everything in it at the usual
//! places. What does not fit is replaced only in the VM, so no arguments for Claude are needed and
//! those of the user keep their meaning.
//!
//! An agent can write to the state, so nothing in it decides which files the next VM gets a copy
//! of. The only exception is the Nix store, see [`Copies`]. Nothing that the settings name is run on
//! the host.

mod account;
mod changes;
mod command;
mod organization;
mod preferences;
mod settings;
mod trust;
mod variables;

use std::{
    env,
    ffi::OsString,
    fs,
    io::ErrorKind,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, ensure};
use hotdesk_rules::{Access, File, HOME, Link, Mount, Rule};
use hotdesk_state_files::{
    Content, Copies, FromHost, Kept, Places, copy_links, hide, name_links, read, read_plain,
};
use serde_json::{Value, json};

use crate::settings::MAX_SETTINGS;
pub use crate::{
    account::usual_address,
    variables::{BASE_URL, forwarded, influence},
};
pub use hotdesk_agent_account::{Account, Address, Api, Influence};
pub use hotdesk_state_files::{Programs, create};
pub use hotdesk_surroundings::Cache;
use hotdesk_surroundings::REPLACED;

/// What users and packages call the program
pub const PROGRAM: &str = "claude";

/// Together with Ctrl, this opens an editor for the prompt.
pub const EDITOR_KEY: char = 'g';

/// Of the file that it opens then
pub const PROMPT_EXTENSION: &str = "md";

/// Folders with what the user has written. The others can be huge, and Claude itself fills them.
const TREES: &[&str] = &[
    "agents",
    "commands",
    "hooks",
    "output-styles",
    "rules",
    "skills",
    "themes",
    "workflows",
];

/// Where links are in the state, apart from the settings, which are handled on their own
const LINKS: Places = Places {
    folders: &[""],
    trees: TREES,
    skipped: &[SETTINGS],
};

/// Settings often name a script next to them. These endings tell that a file is one, and not something that Claude has
/// stored.
const SCRIPTS: &[&str] = &["bash", "js", "mjs", "pl", "py", "rb", "sh", "ts", "zsh"];
const MAX_SCRIPTS: usize = 50;

/// The keys of the user, and what stands for none
const KEYS: (&str, &str) = ("keybindings.json", "{\"bindings\": []}");

/// The usual folder with the state, below the home folder on the host and in the VM
const FOLDER: &str = ".claude";

/// Claude's own file, which mixes preferences with logins and what it knows about projects
const OWN_FILE: &str = ".claude.json";

/// For files that Claude writes itself and that can become large. Without a limit, an agent could fill the memory of the
/// host.
const MAX_OWN_FILE: u64 = 64 << 20;

/// The user's instructions for all projects, relative to the state
pub const INSTRUCTIONS: &[&str] = &["CLAUDE.md"];

const VARIABLE: &str = "CLAUDE_CONFIG_DIR";
const SETTINGS: &str = "settings.json";

/// Variables that nobody else can set. This one decides which folder is mounted, and comes from the host.
pub const RESERVED: &[&str] = &[VARIABLE];
/// Variables of Claude Code. This crate knows which of them make sense in a VM.
pub const DECIDED: &[&str] = &["ANTHROPIC_*", "CLAUDE*"];

/// A login that Claude has stored in the state, as it does in a VM.
const CREDENTIALS: &str = ".credentials.json";
/// A login in the environment.
pub const TOKEN: &str = "CLAUDE_CODE_OAUTH_TOKEN";

/// Has priority over everything that the user, the project or an argument says. Only settings from
/// the servers of an organization come before it.
const MANAGED_SETTINGS: &str = "/etc/claude-code/managed-settings.json";
const MANAGED_MEMORY: &str = "/etc/claude-code/CLAUDE.md";

/// What is only true for Claude, as a part of what it should know about the VM
const OWN_FILES: &str = include_str!("own-files.md");
/// The same if only VMs use the state
const OWN_FILES_OF_VMS: &str = include_str!("own-files-of-vms.md");

/// Without a file, Claude complains if an earlier VM has left a backup of its own in the folder.
const EMPTY: &[u8] = b"{}";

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
                None => home.join(FOLDER),
            },
        })
    }

    /// Where Claude on the host has its own file
    fn own_file(&self, home: &Path) -> PathBuf {
        let folder = if self.is_named { &self.folder } else { home };
        folder.join(OWN_FILE)
    }
}

/// What the rules depend on. All paths are those of the host and without links.
#[derive(Debug)]
pub struct Host<'a> {
    pub home: &'a Path,
    pub project: &'a Path,
    /// The folder with Claude's state on the host. The settings of the user are there.
    pub state: &'a Path,
    /// Where the VM keeps its state
    pub kept: Kept<'a>,
    /// The user's instructions for all projects, if they are not the file in the state
    pub instructions: Option<&'a str>,
    /// Folders that have the same path in the VM, including the state if the VM has the same one.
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
        rules: managed(hotdesk_surroundings::text(
            OWN_FILES,
            Kept::WithUser,
            caches,
            None,
        )),
        ..Section::default()
    }
}

/// What Claude has to know about every VM.
fn managed(text: String) -> Vec<Rule> {
    let settings = json!({ "sandbox": { "enabled": false } });
    vec![
        Rule::File(File::new(MANAGED_SETTINGS, settings.to_string())),
        Rule::File(File::new(MANAGED_MEMORY, text)),
    ]
}

/// The places in the VM that Claude always needs, wherever its state is on the host. `is_usual` is whether the state is
/// certain to be at the usual place there.
pub fn places(is_usual: bool) -> Vec<Rule> {
    let home = Path::new(HOME);
    let folder = home.join(FOLDER);
    let mut rules = vec![Rule::Link(Link {
        destination: folder.clone(),
        path: folder,
    })];
    if is_usual {
        rules.push(Rule::File(File::new(home.join(OWN_FILE), EMPTY)));
    }
    rules
}

/// Fills a new state that only VMs use. `state` is the one of Claude on the host, and `has_login` is whether the session
/// gets a login from a variable.
pub fn fill(folder: &Path, state: &State, home: &Path, has_login: bool) -> Result<()> {
    let file = folder.join(OWN_FILE);
    fs::write(&file, preferences::first(state, home, has_login))
        .with_context(|| format!("cannot write to {}", file.display()))
}

/// The files with logins, and the name of the login in each
fn logins(state: &State, host: &Host) -> Vec<(PathBuf, &'static str)> {
    let (credentials, own_file) = match host.kept {
        Kept::WithUser if state.is_named => (host.state, host.state),
        Kept::WithUser => (host.state, host.home),
        Kept::ForVms(folder) => (folder, folder),
        Kept::Lost => return Vec::new(),
    };
    vec![
        (credentials.join(CREDENTIALS), "claudeAiOauth"),
        (own_file.join(OWN_FILE), "primaryApiKey"),
    ]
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
        logins: logins(state, host),
        ..Section::default()
    };
    let own_files = match host.kept {
        Kept::WithUser if host.instructions.is_some() => &[OWN_FILES, REPLACED].concat(),
        Kept::WithUser => OWN_FILES,
        Kept::ForVms(_) | Kept::Lost => OWN_FILES_OF_VMS,
    };
    section.rules.extend(managed(hotdesk_surroundings::text(
        own_files,
        host.kept,
        host.caches,
        host.instructions,
    )));
    // Nobody can scroll in a pager for Claude.
    for name in ["PAGER", "GIT_PAGER"] {
        section
            .rules
            .push(Rule::Variable(name.to_owned(), "cat".into()));
    }
    let environment: Vec<_> = environment.collect();
    // An empty one is no login for Claude.
    let has_token = environment
        .iter()
        .any(|(name, value)| name == TOKEN && !value.is_empty());
    section.check_variables(&environment, named);
    section.rules.extend(
        variables::forwarded(environment.iter().cloned())
            .map(|(name, value)| Rule::Variable(name, value)),
    );
    if organization::has_limits(Path::new("/"), host.home) {
        section.warnings.push(
            "the settings of your organization for Claude Code do not apply in the VM".to_owned(),
        );
    }

    if host.kept == Kept::WithUser {
        section.add_state_of_user(state, host, trust, has_token)?;
    } else {
        section.add_other_state(state, host, has_token)?;
    }
    Ok(section)
}

impl Section {
    /// For a VM with the same state as Claude on the host
    fn add_state_of_user(
        &mut self,
        state: &State,
        host: &Host,
        trust: &Trust,
        has_token: bool,
    ) -> Result<()> {
        if !state.is_named {
            // The VM only gets a copy, because a single file cannot be shared.
            let path = host.home.join(OWN_FILE);
            let content = match read(&path, u64::MAX)? {
                Content::File(content) => content,
                Content::Missing | Content::TooLarge => EMPTY.to_owned(),
                Content::Link => {
                    self.warnings.push(format!(
                        "Claude does not get {}, because it is a link",
                        path.display()
                    ));
                    EMPTY.to_owned()
                }
            };
            let has_login = has_token || host.state.join(CREDENTIALS).exists();
            let target = Path::new(HOME).join(OWN_FILE);
            let content = self.adjust_state(content, host.project, trust, &target, has_login);
            self.rules.push(Rule::File(File::new(target, content)));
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
        let usual = Path::new(HOME).join(FOLDER);
        // Claude stores paths of files in the folder, for example those of plugins. Use the ones that
        // are right on both sides.
        let target = if state.is_named {
            self.set(VARIABLE, host.state);
            self.link(&usual, host.state);
            host.state
        } else {
            self.set("CLAUDE_CODE_PLUGIN_CACHE_DIR", &host.state.join("plugins"));
            &usual
        };
        self.link_paths_of_host(host, target);
        self.share(host.state, target);

        let mut copies = Copies::new(host.programs);
        self.add_settings(host, target, &mut copies)?;
        let mut broken = copy_links(host.state, target, host.visible, &LINKS, &mut copies);
        if host.instructions.is_some() {
            // Claude gets the others instead. The usual place always leads to the state.
            let rules = hide(
                host.state,
                &usual,
                target == host.state,
                INSTRUCTIONS,
                host.visible,
            )?;
            self.rules.extend(rules);
            broken.retain(|link| !INSTRUCTIONS.iter().any(|name| link == Path::new(name)));
        }
        self.warn_about_links(&broken);
        self.rules.extend(copies.into_files().map(Rule::File));
        Ok(())
    }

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

    /// Lets paths of the host lead to the state in the VM, and commands with "~" or "$HOME".
    fn link_paths_of_host(&mut self, host: &Host, target: &Path) {
        self.link(host.state, target);
        if let Ok(path) = host.state.strip_prefix(host.home) {
            self.link(&Path::new(HOME).join(path), target);
        }
    }

    fn share(&mut self, source: &Path, target: &Path) {
        self.rules.push(Rule::Mount(Mount {
            source: source.to_owned(),
            target: target.to_owned(),
            access: Access::Writable,
        }));
    }

    /// Finds variables that cannot work in the VM.
    fn check_variables(&mut self, environment: &[(OsString, OsString)], named: &[String]) {
        for (name, value) in environment {
            let name = name.to_string_lossy();
            if name == variables::SHELL_PREFIX
                && !value.is_empty()
                && !named.iter().any(|n| *n == name)
            {
                self.warnings.push(format!(
                    "{name} is not passed on, because the VM may not have the program"
                ));
            } else if variables::is_cloud(&name, value) {
                self.warn_about_cloud(&name);
            } else if variables::is_local_api(&name, &value.to_string_lossy()) {
                self.warn_about_local_api(&name);
            }
        }
    }

    /// For a VM with another state than Claude on the host. The user's files are copied over it.
    fn add_other_state(&mut self, state: &State, host: &Host, has_login: bool) -> Result<()> {
        let place = Path::new(HOME).join(FOLDER);
        // Then Claude also keeps its own file there. Without this, it would replace a file next to the folder, which
        // cannot be shared.
        self.set(VARIABLE, &place);
        self.link_paths_of_host(host, &place);
        match host.kept {
            Kept::ForVms(folder) => self.share(folder, &place),
            Kept::WithUser | Kept::Lost => {
                let content = preferences::first(state, host.home, has_login);
                let file = File::new(place.join(OWN_FILE), content);
                self.rules.push(Rule::File(file));
            }
        }

        let mut copies = Copies::new(host.programs);
        let mut from_host = FromHost::new(host.state, &place, host.kept, host.visible);
        let scripts = scripts(host.state);
        for tree in TREES {
            from_host.add_tree(tree, &mut copies);
        }
        for script in &scripts {
            from_host.copy_file(script, TREES, &mut copies);
        }
        let scripts = scripts.iter().map(String::as_str);
        let all: Vec<_> = TREES.iter().copied().chain(scripts).collect();
        let host = Host {
            visible: &from_host.visible(&all),
            ..*host
        };
        let settings = self.read_settings(&host, &mut copies)?;
        if settings.is_some() && self.settings.is_none() {
            // Nobody can say whether there is a login in them.
            self.warnings.push(format!(
                "Claude does not get your settings in {}, because they are no valid JSON",
                host.state.join(SETTINGS).display()
            ));
        }
        let settings = settings.filter(|_| self.settings.is_some());
        let settings = settings.map_or_else(|| EMPTY.into(), |settings| settings.content);
        from_host.add_file(SETTINGS, settings);
        let (name, nothing) = KEYS;
        let keys = read_plain(host.state, Path::new(name), MAX_SETTINGS, &copies);
        from_host.add_file(name, keys.unwrap_or_else(|| nothing.into()));

        self.warn_about_links(&from_host.broken);
        if !from_host.left_out.is_empty() {
            self.warnings.push(format!(
                "Claude does not get everything in {}, because it is too much to copy. These are missing: {}",
                host.state.display(),
                name_links(&from_host.left_out)
            ));
        }
        self.rules.extend(from_host.into_rules());
        self.rules.extend(copies.into_files().map(Rule::File));
        Ok(())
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
        if broken.is_empty() {
            return;
        }
        self.warnings.push(format!(
            "Claude cannot use these links in its folder, because they lead to something that the VM \
             does not get: {}",
            name_links(broken)
        ));
    }
}

/// The names of the scripts directly in the state
fn scripts(state: &Path) -> Vec<String> {
    let entries = fs::read_dir(state).into_iter().flatten().flatten();
    let files = entries.filter(|entry| entry.file_type().is_ok_and(|kind| !kind.is_dir()));
    let names = files.filter_map(|entry| entry.file_name().into_string().ok());
    let is_script = |name: &String| {
        let ending = Path::new(name).extension();
        is_plain(name) && ending.is_some_and(|ending| SCRIPTS.iter().any(|other| ending == *other))
    };
    let mut names: Vec<_> = names.filter(is_script).collect();
    names.sort();
    names.truncate(MAX_SCRIPTS);
    names
}

/// Whether a name is not hidden, and has nothing that a command would have to quote.
fn is_plain(name: &str) -> bool {
    let is_plain = |c: char| c.is_ascii_alphanumeric() || "-_.".contains(c);
    !name.is_empty() && !name.starts_with(['-', '.']) && name.chars().all(is_plain)
}

#[cfg(test)]
mod tests;

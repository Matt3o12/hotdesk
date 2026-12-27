//! Rules that give Antigravity its state in a VM.
//!
//! Antigravity only knows one folder for its state, `~/.gemini`, and also looks for the rules of the user there. There is
//! no other place for a rule that only the VM should have. So the state is mounted somewhere else, and `~/.gemini` is a
//! folder of the VM with a link for everything in the state, and with this one rule. Changes go through the links to the
//! host, and nothing of the VM appears there.
//!
//! An agent can write to the state, so nothing in it decides which files the next VM gets a copy of. The only exception
//! is the Nix store, see [`Copies`]. Nothing that the settings name is run on the host.

mod account;
mod variables;

use std::{
    collections::BTreeSet,
    ffi::{OsStr, OsString},
    fmt::Write,
    fs::{self, DirBuilder},
    io::ErrorKind,
    os::unix::fs::DirBuilderExt,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, bail, ensure};
use hotdesk_agent_account::is_local;
use hotdesk_rules::{Access, File, HOME, Link, Mount, Rule};
use hotdesk_state_files::{Content, Copies, Places, copy_links, name_links, read};
use serde_json::Value;

pub use crate::account::usual_address;
pub use hotdesk_agent_account::{Account, Address, Api};
pub use hotdesk_state_files::Programs;
pub use hotdesk_surroundings::Cache;

/// What users and packages call the program
pub const PROGRAM: &str = "agy";

/// Variables that nobody else can set. This crate switches the updater off.
pub const RESERVED: &[&str] = &[variables::NO_UPDATES];
/// Variables of Antigravity. This crate knows which of them make sense in a VM.
pub const DECIDED: &[&str] = &["AGY_*", "ANTIGRAVITY_*", "GEMINI_*", "GOOGLE_GEMINI_*"];

/// Below the home folder, on the host and in the VM
const FOLDER: &str = ".gemini";
/// Where the state is mounted in the VM, below the home folder. Antigravity protects some of its files from its own
/// tools, partly by the end of their paths, so that stays the same.
const MOUNTED: &str = ".hotdesk/.gemini";

/// What Antigravity creates in its state. It cannot do that in a VM, because the links would lead to nothing. The last
/// one contains what it remembers about the user, and belongs to the desktop app as well.
const FOLDERS: [&str; 3] = [CLI, "config", "antigravity"];
const CLI: &str = "antigravity-cli";

const SETTINGS: &str = "settings.json";
/// A login that Antigravity has stored without a keyring, as it does in a VM
const TOKEN: &str = "antigravity-oauth-token";

/// Antigravity reads both from its state, as rules that always apply.
const RULES: [&str; 2] = ["AGENTS.md", "GEMINI.md"];

/// What is only true for Antigravity, as a part of what it should know about the VM
const OWN_FILES: &str = include_str!("own-files.md");

/// Where links are in the state. Everything else can be huge, and Antigravity itself fills it.
const LINKS: Places = Places {
    folders: &["", CLI, "config"],
    trees: &[
        "antigravity-cli/agents",
        "antigravity-cli/plugins",
        "antigravity-cli/rules",
        "antigravity-cli/skills",
        "antigravity-cli/themes",
        "antigravity-cli/workflows",
        "config/agents",
        "config/global_workflows",
        "config/plugins",
        "config/rules",
        "config/skills",
        "config/workflows",
        "plugins",
        "skills",
    ],
    skipped: &[],
};

/// What else Antigravity reads directly in its state
const READ: [&str; 4] = ["AGENTS.md", "GEMINI.md", "plugins", "skills"];

/// More than anybody writes by hand.
const MAX_SETTINGS: u64 = 2 << 20;
const MAX_TOKEN: u64 = 1 << 20;

/// An agent could create any number of files, and there is a link for each.
const MAX_ENTRIES: usize = 200;

/// Where Antigravity keeps its state on the host.
#[derive(Debug)]
pub struct State {
    pub folder: PathBuf,
}

impl State {
    /// The usual folder, unless the user has named one for hotdesk. It does not have to exist. Antigravity has no
    /// variable for it.
    pub fn locate(home: &Path, named: Option<&Path>) -> Result<Self> {
        let folder = match named {
            Some(folder) => std::path::absolute(folder)
                .with_context(|| format!("{} is not a usable path", folder.display()))?,
            None => home.join(FOLDER),
        };
        Ok(Self { folder })
    }
}

/// What the rules depend on. All paths are those of the host and without links.
#[derive(Debug)]
pub struct Host<'a> {
    pub home: &'a Path,
    /// The folder with Antigravity's state.
    pub state: &'a Path,
    /// Folders that have the same path in the VM, including the state.
    pub visible: &'a [PathBuf],
    pub caches: &'a [Cache],
    pub programs: &'a Programs,
}

/// Which login the settings ask for
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
enum Provider {
    /// That of a Google account, or of an organization
    #[default]
    Usual,
    /// A key for the Gemini API
    Key,
    /// hotdesk has not read the settings.
    Unknown,
}

#[derive(Debug, Default)]
pub struct Section {
    pub rules: Vec<Rule>,
    /// What does not work as the user may expect.
    pub warnings: Vec<String>,
    provider: Provider,
    /// The settings, if they ask for a key that the session does not have
    needs_key: Option<PathBuf>,
    /// Whether the state contains a login
    has_token: bool,
}

/// Creates the folder for the state with what the VM needs in it, as Antigravity itself would do. Returns whether the
/// folder was missing.
pub fn create(folder: &Path) -> Result<bool> {
    let is_new = hotdesk_state_files::create(folder)?;
    for name in FOLDERS {
        let inner = folder.join(name);
        // This does not follow a link.
        match DirBuilder::new().mode(0o700).create(&inner) {
            Err(error) if error.kind() != ErrorKind::AlreadyExists => {
                return Err(error).with_context(|| format!("cannot create {}", inner.display()));
            }
            _ => {}
        }
    }
    Ok(is_new)
}

/// Whether the command line of Antigravity has ever used this folder. The desktop app and older programs of Google have
/// the same one.
pub fn was_used(folder: &Path) -> bool {
    folder.join(CLI).exists()
}

/// Whether a variable only means something to Antigravity, and may contain a login.
pub fn decides(name: &str) -> bool {
    starts().any(|start| name.starts_with(start))
}

/// Whether a pattern with a `*` at the end matches variables that only mean something to Antigravity.
pub fn overlaps(pattern: &str) -> bool {
    let start = pattern.trim_end_matches('*');
    starts().any(|other| start.starts_with(other) || other.starts_with(start))
}

fn starts() -> impl Iterator<Item = &'static str> {
    DECIDED.iter().map(|pattern| pattern.trim_end_matches('*'))
}

/// The places in the VM that Antigravity always needs, wherever its state is on the host.
pub fn places() -> Vec<Rule> {
    let link = |path: &str| {
        let path = Path::new(HOME).join(path);
        Rule::Link(Link {
            destination: path.clone(),
            path,
        })
    };
    vec![link(FOLDER), link(MOUNTED)]
}

/// `named` are the variables that the user passes on or sets on purpose. They reach the VM anyway.
///
/// Nothing on the host is changed. The state has to exist before the VM starts, see [`create`].
pub fn rules(
    host: &Host,
    environment: impl Iterator<Item = (OsString, OsString)>,
    named: &[String],
) -> Result<Section> {
    match fs::metadata(host.state) {
        Ok(metadata) => ensure!(
            metadata.is_dir(),
            "{} is not a folder, but should contain Antigravity's state",
            host.state.display()
        ),
        // It will be created, and is empty then.
        Err(error) if error.kind() == ErrorKind::NotFound => {}
        Err(error) => {
            return Err(error).with_context(|| format!("cannot use {}", host.state.display()));
        }
    }
    let mut copies = Copies::new(host.programs);
    let mut section = Section {
        provider: provider(host.state, &copies)?,
        has_token: has_token(host.state),
        ..Section::default()
    };
    section.add_state(host);

    let environment: Vec<_> = environment.collect();
    section.check_variables(&environment, named, host.state);
    let forwarded = variables::forwarded(environment.into_iter());
    let forwarded = forwarded.map(|(name, value)| Rule::Variable(name, value));
    section.rules.extend(forwarded);
    let own = [
        (variables::NO_UPDATES, "true"),
        // Nobody can scroll in a pager for Antigravity.
        ("PAGER", "cat"),
        ("GIT_PAGER", "cat"),
    ];
    let own = own.map(|(name, value)| Rule::Variable(name.to_owned(), value.into()));
    section.rules.extend(own);

    let mounted = Path::new(HOME).join(MOUNTED);
    let broken = copy_links(host.state, &mounted, host.visible, &LINKS, &mut copies);
    if !broken.is_empty() {
        section.warnings.push(format!(
            "Antigravity cannot use these links in its folder, because they lead to something that the VM does not \
             get: {}",
            name_links(&broken)
        ));
    }
    section.rules.extend(copies.into_files().map(Rule::File));
    Ok(section)
}

impl Section {
    /// Fails if Antigravity would end at once, because its settings ask for a key that the session does not have.
    pub fn check_login(&self) -> Result<()> {
        if let Some(settings) = &self.needs_key {
            bail!(
                "Antigravity's settings in {} ask for a Gemini API key, but {} is not set. Set it in the \
                 environment of hotdesk or in its configuration, or remove modelProvider from the settings to log in \
                 with a Google account. Profiles of your own only get it from the configuration",
                settings.display(),
                variables::KEY
            );
        }
        Ok(())
    }

    /// Mounts the state, and puts the folder together in which Antigravity finds it.
    fn add_state(&mut self, host: &Host) {
        let home = Path::new(HOME);
        let (folder, mounted) = (home.join(FOLDER), home.join(MOUNTED));
        self.rules.push(Rule::Mount(Mount {
            source: host.state.to_owned(),
            target: mounted.clone(),
            access: Access::Writable,
        }));

        let is_there = |name: &str| host.state.join(name).symlink_metadata().is_ok();
        let mut text = hotdesk_surroundings::text(OWN_FILES, host.caches);
        let own = if let Some(free) = RULES.into_iter().find(|name| !is_there(name)) {
            free
        } else {
            // Antigravity puts the other file here.
            let [name, _] = RULES;
            let _ = writeln!(text, "\n@[{name}]({})", mounted.join(name).display());
            name
        };
        self.rules
            .push(Rule::File(File::new(folder.join(own), text)));

        let mut names = BTreeSet::new();
        let mut is_complete = true;
        for entry in fs::read_dir(host.state).into_iter().flatten().flatten() {
            names.insert(entry.file_name());
            if names.len() > MAX_ENTRIES {
                names.pop_last();
                is_complete = false;
            }
        }
        if !is_complete {
            self.warnings.push(format!(
                "Antigravity does not see everything in {}, because there are more than {MAX_ENTRIES} files and \
                 folders. The VM only gets the first {MAX_ENTRIES} in alphabetical order, and what Antigravity itself \
                 reads",
                host.state.display()
            ));
        }
        names.extend(
            READ.into_iter()
                .filter(|name| is_there(name))
                .map(OsString::from),
        );
        // It cannot work without these.
        names.extend(FOLDERS.map(OsString::from));
        names.retain(|name| name != OsStr::new(own));
        for name in names {
            self.link(folder.join(&name), mounted.join(&name));
        }

        // Antigravity and the settings of the user can name files by their path on the host.
        let in_home = host.state.strip_prefix(host.home);
        let in_home = in_home.ok().map(|path| home.join(path));
        for path in [Some(host.state.to_owned()), in_home].into_iter().flatten() {
            if path != folder {
                self.link(path, mounted.clone());
            }
        }
    }

    fn link(&mut self, path: PathBuf, destination: PathBuf) {
        self.rules.push(Rule::Link(Link { path, destination }));
    }

    fn check_variables(
        &mut self,
        environment: &[(OsString, OsString)],
        named: &[String],
        state: &Path,
    ) {
        let get = |name: &str| {
            let mut environment = environment.iter();
            let found = environment.find(|(other, value)| other == name && !value.is_empty());
            found.map(|(_, value)| value)
        };
        let settings = state.join(CLI).join(SETTINGS);
        let is_named = |name: &str| named.iter().any(|other| other == name);
        if self.provider == Provider::Key && get(variables::KEY).is_none() {
            self.needs_key = Some(settings);
        } else if self.provider == Provider::Usual && is_named(variables::KEY) {
            self.warnings.push(format!(
                "Antigravity ignores {}, because its settings do not ask for a key. To use it, add \
                 \"modelProvider\": \"gemini\" to {}",
                variables::KEY,
                settings.display()
            ));
        }
        if get(variables::CLOUD).is_some_and(|value| variables::is_on(value))
            && !named.iter().any(|name| variables::is_cloud_login(name))
        {
            self.warnings.push(format!(
                "{} is set, but the credentials of Google Cloud are not passed on, so Antigravity may not be able to \
                 log in. Name their file in the section [files] of hotdesk's configuration, usually \
                 ~/.config/gcloud/application_default_credentials.json, and variables such as GOOGLE_CLOUD_PROJECT \
                 in [env]",
                variables::CLOUD
            ));
        }
        // Without a key, nobody uses the first one.
        let has_key = self.provider != Provider::Usual;
        let urls = [
            (variables::BASE_URL, has_key),
            (variables::GATEWAY_URL, true),
        ];
        for (name, is_used) in urls {
            if is_used && get(name).is_some_and(|url| is_local(&url.to_string_lossy())) {
                self.warnings.push(format!(
                    "{name} names this computer itself, but in the VM it means the VM. Antigravity can only reach a \
                     server on this computer through another address of it"
                ));
            }
        }
    }
}

/// Reads from the settings which login they ask for. Never fails because of what an agent has written there.
fn provider(state: &Path, copies: &Copies) -> Result<Provider> {
    let folder = state.join(CLI);
    if folder.is_symlink() {
        return Ok(Provider::Unknown);
    }
    let path = folder.join(SETTINGS);
    let content = match read(&path, MAX_SETTINGS)? {
        Content::File(content) => content,
        Content::Missing => return Ok(Provider::Usual),
        Content::TooLarge => return Ok(Provider::Unknown),
        Content::Link => {
            let destination = fs::read_link(&path).unwrap_or_default();
            match copies.read(&destination) {
                Some(content) if copies.contains(&destination) => content,
                // Broken on the host as well
                _ if !path.exists() => return Ok(Provider::Usual),
                _ => return Ok(Provider::Unknown),
            }
        }
    };
    // Antigravity ignores settings that are no JSON, but accepts a mark at the start that some editors write.
    let content = content.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&content);
    let settings: Value = serde_json::from_slice(content).unwrap_or_default();
    Ok(match settings.get("modelProvider") {
        Some(Value::String(name)) if name == "gemini" => Provider::Key,
        _ => Provider::Usual,
    })
}

fn has_token(state: &Path) -> bool {
    let folder = state.join(CLI);
    let content = read(&folder.join(TOKEN), MAX_TOKEN);
    !folder.is_symlink() && matches!(content, Ok(Content::File(content)) if !content.is_empty())
}

#[cfg(test)]
mod tests;
